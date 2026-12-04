//! Bounded, synchronous MongoDB framing. No allocation trusts an unvalidated
//! client length. Malformed frames are connection-fatal; command errors are BSON.
use crate::{error::Error, MAX_BSON_BYTES, MAX_MESSAGE_BYTES, MAX_WRITE_BATCH_SIZE};
use bson::{Bson, Document};
use mako_mongodb_compression::Algorithm;
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, Read, Write};

pub const OP_REPLY: i32 = 1;
pub const OP_QUERY: i32 = 2004;
pub const OP_COMPRESSED: i32 = 2012;
pub const OP_MSG: i32 = 2013;

const _: () = assert!(MAX_MESSAGE_BYTES - 16 == mako_mongodb_compression::MAX_PAYLOAD);

// MongoDB's BSONObjMaxWireMessageSize allows command metadata around a full
// user document. The storage layer checks the separate 16 MiB document limit.
const MAX_WIRE_BSON_BYTES: usize = MAX_BSON_BYTES + 32 * 1024;
const MAX_WIRE_DEPTH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    Message,
    Legacy,
    LegacyFailure,
}

#[derive(Debug)]
pub struct Request {
    pub id: i32,
    pub command: Document,
    pub reply: ReplyKind,
    pub more_to_come: bool,
    /// Reply with CRC-32C when the client supplied a checksummed OP_MSG.
    pub checksum: bool,
    /// Compressed requests receive replies through the same compressor.
    pub compressor: Option<Algorithm>,
    /// Framing succeeded, but BSON validation rejected the command before it
    /// could be decoded into owned values. Never execute its partial document.
    pub command_error: Option<Error>,
    /// Original fields for commands whose typed parsers preserve duplicates.
    pub(crate) ordered_command: Option<Vec<u8>>,
    pub(crate) has_document_sequences: bool,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Clean EOF before a frame is distinct from a truncated frame. An idle
/// connection can wait for its next message across socket timeouts; once the
/// first byte arrives, a timeout leaves an incomplete frame and is fatal.
pub fn read_request(reader: &mut impl Read) -> io::Result<Option<Request>> {
    loop {
        let Some(frame) = read_frame(reader)? else {
            return Ok(None);
        };
        let (plain, compressor) = expand(&frame)?;
        if plain.len() < 20 {
            return Err(invalid("message has no operation data"));
        }
        // A second envelope is never recursively decompressed. Unknown
        // non-command opcodes are discarded after their minimum framing check.
        let opcode = i32::from_le_bytes(plain[12..16].try_into().unwrap());
        if !matches!(opcode, OP_MSG | OP_QUERY | 2001 | 2002 | 2005 | 2006 | 2007) {
            continue;
        }
        let mut request = decode_plain(&plain)?;
        request.compressor = compressor;
        return Ok(Some(request));
    }
}

fn read_frame(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0u8; 4];
    loop {
        match reader.read(&mut prefix[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(error) => return Err(error),
        }
    }
    reader.read_exact(&mut prefix[1..])?;
    let length = i32::from_le_bytes(prefix);
    if !(16..=MAX_MESSAGE_BYTES as i32).contains(&length) {
        return Err(invalid("invalid message length"));
    }
    let mut frame = vec![0; length as usize];
    frame[..4].copy_from_slice(&prefix);
    reader.read_exact(&mut frame[4..])?;
    Ok(Some(frame))
}

pub fn decode(frame: &[u8]) -> io::Result<Request> {
    let (plain, compressor) = expand(frame)?;
    let mut request = decode_plain(&plain)?;
    request.compressor = compressor;
    Ok(request)
}

fn expand(frame: &[u8]) -> io::Result<(Cow<'_, [u8]>, Option<Algorithm>)> {
    if !(16..=MAX_MESSAGE_BYTES).contains(&frame.len()) {
        return Err(invalid("invalid frame size"));
    }
    let mut input = Input(frame);
    if input.i32()? != frame.len() as i32 {
        return Err(invalid("message length mismatch"));
    }
    let id = input.i32()?;
    if input.i32()? != 0 {
        return Err(invalid("client responseTo must be zero"));
    }
    if input.i32()? != OP_COMPRESSED {
        return Ok((Cow::Borrowed(frame), None));
    }
    let original = input.i32()?;
    let expected =
        usize::try_from(input.i32()?).map_err(|_| invalid("negative decompressed size"))?;
    let algorithm =
        Algorithm::from_id(input.take(1)?[0]).ok_or_else(|| invalid("unknown wire compressor"))?;
    let payload = mako_mongodb_compression::decompress(input.0, expected, algorithm)
        .map_err(|error| invalid(error.to_string()))?;
    let mut plain = Vec::with_capacity(16 + payload.len());
    for value in [(16 + payload.len()) as i32, id, 0, original] {
        plain.extend_from_slice(&value.to_le_bytes());
    }
    plain.extend_from_slice(&payload);
    Ok((Cow::Owned(plain), Some(algorithm)))
}

fn decode_plain(frame: &[u8]) -> io::Result<Request> {
    if !(16..=MAX_MESSAGE_BYTES).contains(&frame.len()) {
        return Err(invalid("invalid frame size"));
    }
    let mut input = Input(frame);
    if input.i32()? != frame.len() as i32 {
        return Err(invalid("message length mismatch"));
    }
    let id = input.i32()?;
    if input.i32()? != 0 {
        return Err(invalid("client responseTo must be zero"));
    }
    let opcode = input.i32()?;
    let mut command_error = None;
    match opcode {
        OP_MSG => {
            let flags = input.i32()? as u32;
            if flags & 0xffff & !3 != 0 {
                return Err(invalid("unknown required OP_MSG flag"));
            }
            if flags & 1 != 0 {
                if input.0.len() < 4 {
                    return Err(invalid("missing OP_MSG checksum"));
                }
                let split = frame.len() - 4;
                let expected = u32::from_le_bytes(frame[split..].try_into().unwrap());
                if crc32c::crc32c(&frame[..split]) != expected {
                    return Err(invalid("OP_MSG checksum mismatch"));
                }
                input.0 = &input.0[..input.0.len() - 4];
            }
            let mut body = None;
            let mut ordered_command = None;
            let mut sequences = Vec::new();
            let mut names = HashSet::new();
            while !input.0.is_empty() {
                match input.take(1)?[0] {
                    0 => {
                        if body.is_some() {
                            return Err(invalid("multiple OP_MSG bodies"));
                        }
                        body =
                            Some(input.document(&mut command_error, Some(&mut ordered_command))?);
                    }
                    1 => {
                        let length = input.i32()?;
                        if length < 5 {
                            return Err(invalid("invalid sequence length"));
                        }
                        let mut sequence = Input(input.take(length as usize - 4)?);
                        let name = sequence.cstring()?.to_owned();
                        if name.is_empty() || name.contains('.') || !names.insert(name.clone()) {
                            return Err(invalid("invalid or duplicate sequence identifier"));
                        }
                        let mut documents = Vec::new();
                        while !sequence.0.is_empty() {
                            if documents.len() >= MAX_WRITE_BATCH_SIZE {
                                return Err(invalid("too many documents in sequence"));
                            }
                            documents
                                .push(Bson::Document(sequence.document(&mut command_error, None)?));
                        }
                        sequences.push((name, documents));
                    }
                    _ => return Err(invalid("unknown OP_MSG section kind")),
                }
            }
            let mut command = body.ok_or_else(|| invalid("missing OP_MSG body"))?;
            let has_document_sequences = !sequences.is_empty();
            for (name, documents) in sequences {
                if command.contains_key(&name) {
                    return Err(invalid("sequence conflicts with body field"));
                }
                // These commands parse the body without document-sequence fields.
                if ordered_command.is_some() {
                    continue;
                }
                command.insert(name, documents);
            }
            Ok(Request {
                id,
                command,
                reply: ReplyKind::Message,
                more_to_come: flags & 2 != 0,
                checksum: flags & 1 != 0,
                compressor: None,
                command_error,
                ordered_command,
                has_document_sequences,
            })
        }
        OP_QUERY => {
            let flags = input.i32()?;
            let namespace = input.cstring()?.to_owned();
            let Some(database) = namespace.strip_suffix(".$cmd").filter(|db| !db.is_empty()) else {
                return Ok(legacy_failure(id, "OP_QUERY"));
            };
            if input.i32()? != 0 || !matches!(input.i32()?, -1 | 1) {
                return Err(invalid("invalid legacy handshake query"));
            }
            let mut command = input.document(&mut command_error, None)?;
            if !input.0.is_empty() {
                return Err(invalid("trailing legacy query data"));
            }
            if flags & !4 != 0 {
                return Err(invalid("unsupported legacy query flags"));
            }
            command.insert("$db", database);
            // Legacy query conversion reports BSON validation failures under
            // InvalidBSON instead of preserving OP_MSG's Overflow status.
            if let Some(error) = &mut command_error {
                error.code = 22;
                error.name = "InvalidBSON";
            } else if !matches!(
                command.keys().next().map(String::as_str),
                Some("hello" | "isMaster" | "ismaster")
            ) {
                let name = command.keys().next().map(String::as_str).unwrap_or("");
                command_error = Some(Error::new(352, "UnsupportedOpQueryCommand", format!("Unsupported OP_QUERY command: {name}. The client driver may require an upgrade. For more details see https://dochub.mongodb.org/core/legacy-opcode-removal")));
            }
            Ok(Request {
                id,
                command,
                reply: ReplyKind::Legacy,
                more_to_come: false,
                checksum: false,
                compressor: None,
                command_error,
                ordered_command: None,
                has_document_sequences: false,
            })
        }
        2005 => {
            input.i32()?;
            input.cstring_bytes()?;
            Ok(legacy_failure(id, "OP_GET_MORE"))
        }
        _ => Err(invalid(format!("unsupported opcode {opcode}"))),
    }
}

fn legacy_failure(id: i32, opcode: &str) -> Request {
    Request {
        id,
        command: Document::new(),
        reply: ReplyKind::LegacyFailure,
        more_to_come: false,
        checksum: false,
        compressor: None,
        command_error: Some(Error::new(5739101, "Location5739101", format!("{opcode} is no longer supported. The client driver may require an upgrade. For more details see https://dochub.mongodb.org/core/legacy-opcode-removal"))),
        ordered_command: None,
        has_document_sequences: false,
    }
}

pub fn write_response(
    writer: &mut impl Write,
    request: &Request,
    response_id: i32,
    body: &Document,
) -> io::Result<()> {
    if request.more_to_come {
        return Ok(());
    }
    let legacy_error = if request.reply == ReplyKind::LegacyFailure {
        Some(bson::doc! {
            "$err": body.get("errmsg").ok_or_else(|| invalid("missing legacy error message"))?.clone(),
            "code": body.get("code").ok_or_else(|| invalid("missing legacy error code"))?.clone(),
            "ok": 0.0,
        })
    } else {
        None
    };
    let body = legacy_error.as_ref().unwrap_or(body);
    let legacy = request.reply != ReplyKind::Message;
    let mut document =
        crate::codec::encode_reply(body).map_err(|error| invalid(error.to_string()))?;
    // Replies have a separate size allowance around the user-document limit.
    // Report a command error while retaining the connection and framing IDs.
    let extra = if legacy { 20 } else { 5 };
    let checksum_bytes = if request.checksum { 4 } else { 0 };
    let mut length = 16 + extra + document.len() + checksum_bytes;
    if length > MAX_WIRE_BSON_BYTES {
        let failure = Error::new(
            10334,
            "BSONObjectTooLarge",
            format!(
                "BSON size limit hit while building Message. Size: {length} (0x{length:X}); maxSize: {MAX_WIRE_BSON_BYTES}(16MB)"
            ),
        );
        document = crate::codec::encode(&failure.response())
            .map_err(|error| invalid(error.to_string()))?;
        length = 16 + extra + document.len() + checksum_bytes;
    }
    let opcode = if legacy { OP_REPLY } else { OP_MSG };
    let mut frame = Vec::with_capacity(length);
    for value in [length as i32, response_id, request.id, opcode] {
        frame.extend_from_slice(&value.to_le_bytes());
    }
    if legacy {
        let flags: i32 = if request.reply == ReplyKind::LegacyFailure {
            2
        } else {
            8
        };
        frame.extend_from_slice(&flags.to_le_bytes());
        frame.extend_from_slice(&0i64.to_le_bytes());
        frame.extend_from_slice(&0i32.to_le_bytes());
        frame.extend_from_slice(&1i32.to_le_bytes());
    } else {
        frame.extend_from_slice(&i32::from(request.checksum).to_le_bytes());
        frame.push(0);
    }
    frame.extend_from_slice(&document);
    if request.checksum {
        let checksum = crc32c::crc32c(&frame);
        frame.extend_from_slice(&checksum.to_le_bytes());
    }
    if let Some(algorithm) = request.compressor {
        let compressed = mako_mongodb_compression::compress(&frame[16..], algorithm)
            .map_err(|error| invalid(error.to_string()))?;
        let length = 25 + compressed.len();
        if length > MAX_MESSAGE_BYTES {
            return Err(invalid("compressed response exceeds maximum message size"));
        }
        let mut envelope = Vec::with_capacity(length);
        for value in [
            length as i32,
            response_id,
            request.id,
            OP_COMPRESSED,
            opcode,
            (frame.len() - 16) as i32,
        ] {
            envelope.extend_from_slice(&value.to_le_bytes());
        }
        envelope.push(algorithm as u8);
        envelope.extend_from_slice(&compressed);
        writer.write_all(&envelope)
    } else {
        writer.write_all(&frame)
    }
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        if length > self.0.len() {
            return Err(invalid("truncated wire field"));
        }
        let (value, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(value)
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn cstring(&mut self) -> io::Result<&'a str> {
        std::str::from_utf8(self.cstring_bytes()?).map_err(|_| invalid("invalid UTF-8 cstring"))
    }
    fn cstring_bytes(&mut self) -> io::Result<&'a [u8]> {
        let end = self
            .0
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| invalid("unterminated cstring"))?;
        let bytes = self.take(end + 1)?;
        Ok(&bytes[..end])
    }
    fn document(
        &mut self,
        command_error: &mut Option<Error>,
        ordered: Option<&mut Option<Vec<u8>>>,
    ) -> io::Result<Document> {
        if self.0.len() < 4 {
            return Err(invalid("truncated BSON length"));
        }
        let length = i32::from_le_bytes(self.0[..4].try_into().unwrap());
        if !(5..=MAX_WIRE_BSON_BYTES as i32).contains(&length) {
            return Err(invalid("invalid BSON length"));
        }
        let bytes = self.take(length as usize)?;
        let raw =
            bson::RawDocument::from_bytes(bytes).map_err(|error| invalid(error.to_string()))?;
        let preserve_duplicates = ordered.is_some()
            && matches!(
                raw.iter_elements()
                    .next()
                    .transpose()
                    .map_err(|error| invalid(error.to_string()))?
                    .map(|field| field.key()),
                Some(
                    "commitTransaction"
                        | "abortTransaction"
                        | "buildInfo"
                        | "buildinfo"
                        | "connectionStatus"
                        | "currentOp"
                        | "killOp"
                )
            );
        let ordered_documents = if ordered.is_some()
            && raw
                .iter_elements()
                .next()
                .transpose()
                .map_err(|error| invalid(error.to_string()))?
                .is_some_and(|field| field.key() == "aggregate")
        {
            crate::operation_source::raw_options(raw).map_err(|error| invalid(error.to_string()))?
        } else {
            Vec::new()
        };
        let mut ordered_documents: Vec<_> = ordered_documents.iter().map(|(_, raw)| *raw).collect();
        let collection_read = ordered.is_some()
            && raw
                .iter_elements()
                .next()
                .transpose()
                .map_err(|error| invalid(error.to_string()))?
                .is_some_and(|field| {
                    matches!(
                        field.key(),
                        "find" | "aggregate" | "count" | "distinct" | "getMore"
                    )
                });
        let mut ordered_metadata = false;
        if collection_read {
            for field in raw.iter_elements() {
                let field = field.map_err(|error| invalid(error.to_string()))?;
                if matches!(field.key(), "readConcern" | "$readPreference") {
                    ordered_metadata = true;
                    if field.element_type() == bson::spec::ElementType::EmbeddedDocument {
                        let document = field
                            .value()
                            .map_err(|error| invalid(error.to_string()))?
                            .as_document()
                            .expect("embedded document");
                        ordered_documents.push(document);
                    }
                }
            }
        }
        if !validate_document(
            raw,
            0,
            preserve_duplicates,
            &ordered_documents,
            collection_read,
        )? {
            *command_error = Some(Error::new(
                15,
                "Overflow",
                "BSONObj exceeds maximum nested object depth",
            ));
            return Ok(Document::new());
        }
        if preserve_duplicates || !ordered_documents.is_empty() || ordered_metadata {
            *ordered.expect("body capture requested") = Some(bytes.to_vec());
        }
        crate::codec::decode(bytes).map_err(|error| invalid(error.to_string()))
    }
}

// Validate before the owned BSON decoder recurses. The wire envelope can add
// levels around a user document; the storage layer enforces its separate limit.
fn validate_document(
    document: &bson::RawDocument,
    depth: usize,
    preserve_duplicates: bool,
    ordered_documents: &[&bson::RawDocument],
    read_metadata_duplicates: bool,
) -> io::Result<bool> {
    if depth > MAX_WIRE_DEPTH {
        return Ok(false);
    }
    let preserve_duplicates = preserve_duplicates
        || ordered_documents
            .iter()
            .any(|raw| std::ptr::eq(*raw, document));
    let mut fields = HashSet::new();
    for element in document.iter_elements() {
        let element = element.map_err(|error| invalid(error.to_string()))?;
        if !preserve_duplicates
            && !fields.insert(element.key())
            && !(read_metadata_duplicates
                && matches!(element.key(), "readConcern" | "$readPreference"))
        {
            return Err(invalid("duplicate BSON field"));
        }
        if !validate_element(element, depth, preserve_duplicates, ordered_documents)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn validate_element(
    element: bson::raw::RawElement<'_>,
    depth: usize,
    preserve_duplicates: bool,
    ordered_documents: &[&bson::RawDocument],
) -> io::Result<bool> {
    // Raw iteration validates lengths and terminators without interpreting
    // string payload bytes as UTF-8. Names and other text keep their checks.
    if element.element_type() == bson::spec::ElementType::String {
        return Ok(true);
    }
    validate_value(
        element
            .value()
            .map_err(|error| invalid(error.to_string()))?,
        depth,
        preserve_duplicates,
        ordered_documents,
    )
}

fn validate_value(
    value: bson::RawBsonRef<'_>,
    depth: usize,
    preserve_duplicates: bool,
    ordered_documents: &[&bson::RawDocument],
) -> io::Result<bool> {
    match value {
        bson::RawBsonRef::Document(document) => validate_document(
            document,
            depth + 1,
            preserve_duplicates,
            ordered_documents,
            false,
        ),
        bson::RawBsonRef::Array(array) => {
            // The array itself counts, even when it contains no elements.
            if depth >= MAX_WIRE_DEPTH {
                return Ok(false);
            }
            let document = bson::RawDocument::from_bytes(array.as_bytes())
                .map_err(|error| invalid(error.to_string()))?;
            for element in document.iter_elements() {
                if !validate_element(
                    element.map_err(|error| invalid(error.to_string()))?,
                    depth + 1,
                    preserve_duplicates,
                    ordered_documents,
                )? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        // The BSON validator counts the code wrapper and its scope separately.
        bson::RawBsonRef::JavaScriptCodeWithScope(code) => validate_document(
            code.scope,
            depth + 2,
            preserve_duplicates,
            ordered_documents,
            false,
        ),
        _ => Ok(true),
    }
}
