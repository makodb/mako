//! Bounded, synchronous MongoDB framing. No allocation trusts an unvalidated
//! client length. Malformed frames are connection-fatal; command errors are BSON.
use crate::{error::Error, MAX_BSON_BYTES, MAX_MESSAGE_BYTES, MAX_WRITE_BATCH_SIZE};
use bson::{Bson, Document};
use mako_mongodb_compression::Algorithm;
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, Read, Write};

#[path = "wire_schema.rs"]
mod schema;

#[cfg(test)]
#[path = "wire_capacity_tests.rs"]
mod capacity_tests;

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
    /// OP_MSG exhaustAllowed permits chained getMore and hello responses.
    pub exhaust_allowed: bool,
    /// Reply with CRC-32C when the client supplied a checksummed OP_MSG.
    pub checksum: bool,
    /// Compressed requests receive replies through the same compressor.
    pub compressor: Option<Algorithm>,
    /// Framing succeeded, but validation rejected the command during
    /// decoding. Never execute its partial document.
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
    Ok(read_metered(reader)?.map(|(request, _)| request))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FrameSize {
    pub logical: usize,
    pub physical: usize,
}

pub(crate) fn read_metered(reader: &mut impl Read) -> io::Result<Option<(Request, FrameSize)>> {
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
        return Ok(Some((
            request,
            FrameSize {
                logical: plain.len(),
                physical: frame.len(),
            },
        )));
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
            let mut checksum_matches = true;
            if flags & 1 != 0 {
                if input.0.len() <= 4 {
                    return Ok(message_failure(
                        id,
                        flags,
                        Error::new(
                            51252,
                            "Location51252",
                            "Invalid message size for an OpMsg containing a checksum",
                        ),
                    ));
                }
                let split = frame.len() - 4;
                let expected = u32::from_le_bytes(frame[split..].try_into().unwrap());
                checksum_matches = crc32c::crc32c(&frame[..split]) == expected;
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
                            return Ok(message_failure(
                                id,
                                flags,
                                Error::new(
                                    40430,
                                    "Location40430",
                                    "Multiple body sections in message",
                                ),
                            ));
                        }
                        body = Some(input.document(
                            &mut command_error,
                            Some(&mut ordered_command),
                            None,
                        )?);
                        if let Some(error) = command_error {
                            return Ok(message_failure(id, flags, error));
                        }
                    }
                    1 => {
                        if sequences.len() >= 2 {
                            return Err(invalid("too many OP_MSG document sequences"));
                        }
                        if input.0.len() < 4 {
                            return Ok(message_failure(id, flags, Error::new(15, "Overflow", format!("buffer size too small to read (4) bytes out of buffer[{}] at offset: 0", input.0.len()))));
                        }
                        let length = input.i32()?;
                        let remaining = length.wrapping_sub(4) as u32 as usize;
                        if remaining > input.0.len() {
                            return Ok(message_failure(id, flags, Error::new(15, "Overflow", format!("Invalid advance ({remaining}) past end of buffer[{}] at offset: 0", input.0.len()))));
                        }
                        let mut sequence = Input(input.take(remaining)?);
                        if !sequence.0.contains(&0) {
                            return Ok(message_failure(id, flags, Error::new(15, "Overflow", format!("couldn't locate terminal char (\\u0000) in buffer[{}] at offset: 0", sequence.0.len()))));
                        }
                        let name = sequence.cstring_bytes()?.to_vec();
                        if !names.insert(name.clone()) {
                            let mut message = b"Duplicate document sequence: ".to_vec();
                            message.extend_from_slice(&name);
                            return Ok(message_failure(
                                id,
                                flags,
                                Error::from_bytes(40431, "Location40431", message),
                            ));
                        }
                        let mut documents = Vec::new();
                        while !sequence.0.is_empty() {
                            if documents.len() >= MAX_WRITE_BATCH_SIZE {
                                // The frame is already buffered. Discard its prefix without
                                // closing the socket or materializing the remaining documents.
                                return Ok(message_failure(
                                    id,
                                    flags,
                                    Error::new(
                                        16,
                                        "InvalidLength",
                                        format!("Write batch exceeds {MAX_WRITE_BATCH_SIZE} operations."),
                                    ),
                                ));
                            }
                            documents.push(Bson::Document(sequence.document(
                                &mut command_error,
                                None,
                                Some(&name),
                            )?));
                            if let Some(error) = command_error {
                                return Ok(message_failure(id, flags, error));
                            }
                        }
                        sequences.push((name, documents));
                    }
                    2 => {
                        return Ok(message_failure(
                            id,
                            flags,
                            Error::new(13, "Unauthorized", "Unsupported Security Token provided"),
                        ))
                    }
                    kind => {
                        return Ok(message_failure(
                            id,
                            flags,
                            Error::new(
                                40432,
                                "Location40432",
                                format!("Unknown section kind {kind}"),
                            ),
                        ))
                    }
                }
            }
            let Some(mut command) = body else {
                return Ok(message_failure(
                    id,
                    flags,
                    Error::new(40587, "Location40587", "OP_MSG messages must have a body"),
                ));
            };
            let has_document_sequences = !sequences.is_empty();
            for (name, documents) in sequences {
                if std::str::from_utf8(&name).is_ok_and(|name| command.contains_key(name)) {
                    let mut message =
                        b"Duplicate field between body and document sequence ".to_vec();
                    message.extend_from_slice(&name);
                    return Ok(message_failure(
                        id,
                        flags,
                        Error::from_bytes(40433, "Location40433", message),
                    ));
                }
                // These commands parse the body without document-sequence fields.
                if ordered_command.is_some()
                    || command.keys().next().is_some_and(|name| name == "ping")
                {
                    continue;
                }
                let name = String::from_utf8(name).map_err(|error| invalid(error.to_string()))?;
                command.insert(name, documents);
            }
            if !checksum_matches {
                return Err(invalid("OP_MSG checksum mismatch"));
            }
            Ok(Request {
                id,
                command,
                reply: ReplyKind::Message,
                more_to_come: flags & 2 != 0,
                exhaust_allowed: flags & (1 << 16) != 0,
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
            let mut command = input.document(&mut command_error, None, None)?;
            if command_error.is_none() && !input.0.is_empty() {
                return Err(invalid("trailing legacy query data"));
            }
            if flags & !4 != 0 {
                return Err(invalid("unsupported legacy query flags"));
            }
            command.insert("$db", database);
            if command_error.is_none() {
                let size = crate::codec::encode(&command)
                    .map_err(|error| invalid(error.to_string()))?
                    .len();
                if size > MAX_BSON_BYTES + 16 * 1024 {
                    command_error = Some(crate::wire_bson::oversized(
                        size,
                        MAX_BSON_BYTES + 16 * 1024,
                        command
                            .iter()
                            .next()
                            .map(|(key, value)| (key.as_bytes(), value)),
                    ));
                }
            }
            // Legacy query conversion reports BSON validation failures under
            // InvalidBSON instead of preserving OP_MSG's Overflow status.
            if let Some(error) = &mut command_error {
                if matches!(error.code, 15 | 22) {
                    error.code = 22;
                    error.name = "InvalidBSON";
                    let mut message = b"Client Error: bad object in message: ".to_vec();
                    message.append(&mut error.message);
                    error.message = message;
                }
            } else if !matches!(
                command.keys().next().and_then(bson::FieldName::as_str),
                Some("hello" | "isMaster" | "ismaster")
            ) {
                let name = command
                    .keys()
                    .next()
                    .map(bson::FieldName::as_bytes)
                    .unwrap_or(b"");
                command_error = Some(Error::from_bytes(352, "UnsupportedOpQueryCommand", [b"Unsupported OP_QUERY command: ".as_slice(), name, b". The client driver may require an upgrade. For more details see https://dochub.mongodb.org/core/legacy-opcode-removal"].concat()));
            }
            Ok(Request {
                id,
                command,
                reply: ReplyKind::Legacy,
                more_to_come: false,
                exhaust_allowed: false,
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

fn message_failure(id: i32, flags: u32, error: Error) -> Request {
    Request {
        id,
        command: Document::new(),
        reply: ReplyKind::Message,
        more_to_come: flags & 2 != 0,
        exhaust_allowed: false,
        checksum: flags & 1 != 0,
        compressor: None,
        command_error: Some(error),
        ordered_command: None,
        has_document_sequences: false,
    }
}

fn legacy_failure(id: i32, opcode: &str) -> Request {
    Request {
        id,
        command: Document::new(),
        reply: ReplyKind::LegacyFailure,
        more_to_come: false,
        exhaust_allowed:false,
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
    write_metered(writer, request, response_id, body, false).map(|_| ())
}

pub(crate) fn write_metered(
    writer: &mut impl Write,
    request: &Request,
    response_id: i32,
    body: &Document,
    mut more: bool,
) -> io::Result<(FrameSize, bool)> {
    if request.more_to_come {
        return Ok((FrameSize::default(), false));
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
        more = false;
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
        let flags = i32::from(request.checksum) | if more { 2 } else { 0 };
        frame.extend_from_slice(&flags.to_le_bytes());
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
        writer.write_all(&envelope)?;
        Ok((
            FrameSize {
                logical: frame.len(),
                physical: envelope.len(),
            },
            more,
        ))
    } else {
        writer.write_all(&frame)?;
        Ok((
            FrameSize {
                logical: frame.len(),
                physical: frame.len(),
            },
            more,
        ))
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
        sequence_name: Option<&[u8]>,
    ) -> io::Result<Document> {
        let length = match crate::wire_bson::validate(self.0) {
            Ok(length) => length,
            Err(error) => {
                *command_error = Some(error);
                self.0 = &[];
                return Ok(Document::new());
            }
        };
        let bytes = self.take(length)?;
        let maximum = if ordered.is_some() {
            MAX_WIRE_BSON_BYTES
        } else {
            MAX_BSON_BYTES + 16 * 1024
        };
        if length > maximum {
            *command_error = Some(crate::wire_bson::oversized_bytes(bytes, maximum));
            self.0 = &[];
            return Ok(Document::new());
        }
        let raw =
            bson::RawDocument::from_bytes(bytes).map_err(|error| invalid(error.to_string()))?;
        let name = raw
            .iter_elements()
            .next()
            .transpose()
            .map_err(|error| invalid(error.to_string()))?
            .map(|field| field.key_bytes());
        let preserve_duplicates = ordered.is_some()
            && (name.is_some_and(|name| {
                !crate::command_catalog::contains(name)
                    || std::str::from_utf8(name)
                        .ok()
                        .and_then(crate::deployment_command::lookup)
                        .is_some()
            }) || matches!(
                name,
                Some(
                    b"commitTransaction"
                        | b"abortTransaction"
                        | b"buildInfo"
                        | b"buildinfo"
                        | b"connectionStatus"
                        | b"getCmdLineOpts"
                        | b"getParameter"
                        | b"setParameter"
                        | b"whatsmyuri"
                        | b"listCommands"
                        | b"explain"
                        | b"currentOp"
                        | b"killOp"
                        | b"planCacheClear"
                        | b"planCacheSetFilter"
                        | b"configureQueryAnalyzer"
                        | b"createSearchIndexes"
                        | b"listSearchIndexes"
                        | b"dropSearchIndex"
                        | b"updateSearchIndex"
                        | b"setIndexCommitQuorum"
                        | b"reIndex"
                        | b"convertToCapped"
                        | b"cloneCollectionAsCapped"
                        | b"compact"
                        | b"autoCompact"
                        | b"fsync"
                        | b"fsyncUnlock"
                        | b"lockInfo"
                        | b"connPoolStats"
                        | b"splitVector"
                        | b"dbCheck"
                        | b"checkShardingIndex"
                        | b"autoSplitVector"
                        | b"connPoolSync"
                        | b"features"
                        | b"dropConnections"
                        | b"shutdown"
                        | b"rotateCertificates"
                        | b"logRotate"
                        | b"getLog"
                        | b"serverStatus"
                        | b"hostInfo"
                        | b"top"
                        | b"applyOps"
                        | b"mapReduce"
                        | b"mapreduce"
                        | b"profile"
                        | b"createRole"
                        | b"dropAllRolesFromDatabase"
                        | b"dropRole"
                        | b"grantPrivilegesToRole"
                        | b"grantRolesToRole"
                        | b"invalidateUserCache"
                        | b"revokePrivilegesFromRole"
                        | b"revokeRolesFromRole"
                        | b"rolesInfo"
                        | b"updateRole"
                        | b"createUser"
                        | b"dropAllUsersFromDatabase"
                        | b"dropUser"
                        | b"grantRolesToUser"
                        | b"revokeRolesFromUser"
                        | b"updateUser"
                        | b"usersInfo"
                        | b"authenticate"
                        | b"logout"
                        | b"saslStart"
                        | b"saslContinue"
                        | b"getClusterParameter"
                        | b"setClusterParameter"
                        | b"setFeatureCompatibilityVersion"
                        | b"compactStructuredEncryptionData"
                        | b"setQuerySettings"
                        | b"removeQuerySettings"
                        | b"planCacheListFilters"
                        | b"planCacheClearFilters"
                )
            ));
        let ordered_documents = if ordered.is_some()
            && raw
                .iter_elements()
                .next()
                .transpose()
                .map_err(|error| invalid(error.to_string()))?
                .is_some_and(|field| field.key_bytes() == b"aggregate")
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
                        field.key_bytes(),
                        b"find" | b"aggregate" | b"count" | b"distinct" | b"getMore"
                    )
                });
        let mut ordered_metadata = false;
        if collection_read {
            for field in raw.iter_elements() {
                let field = field.map_err(|error| invalid(error.to_string()))?;
                if matches!(field.key_bytes(), b"readConcern" | b"$readPreference") {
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
        let schema_documents = if ordered.is_some() {
            schema::documents(raw)?
        } else if let Some(name) = sequence_name {
            schema::sequence_documents(raw, name)?
        } else {
            HashSet::new()
        };
        if !validate_document(
            raw,
            0,
            preserve_duplicates,
            &ordered_documents,
            &schema_documents,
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
    schema_documents: &HashSet<usize>,
    read_metadata_duplicates: bool,
) -> io::Result<bool> {
    if depth > MAX_WIRE_DEPTH {
        return Ok(false);
    }
    let preserve_duplicates = preserve_duplicates
        || ordered_documents
            .iter()
            .any(|raw| std::ptr::eq(*raw, document));
    let schema_duplicates = schema_documents.contains(&(document.as_bytes().as_ptr() as usize));
    let mut fields = HashSet::new();
    for element in document.iter_elements() {
        let element = element.map_err(|error| invalid(error.to_string()))?;
        if !preserve_duplicates
            && !schema_duplicates
            && !fields.insert(element.key_bytes())
            && !(read_metadata_duplicates
                && matches!(element.key_bytes(), b"readConcern" | b"$readPreference"))
        {
            return Err(invalid("duplicate BSON field"));
        }
        if !validate_element(
            element,
            depth,
            preserve_duplicates,
            ordered_documents,
            schema_documents,
        )? {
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
    schema_documents: &HashSet<usize>,
) -> io::Result<bool> {
    // The structural validator has already checked these scalar payloads.
    // The client BSON model cannot decode all server-accepted legacy bytes.
    use bson::spec::ElementType;
    if matches!(
        element.element_type(),
        ElementType::String
            | ElementType::JavaScriptCode
            | ElementType::Symbol
            | ElementType::RegularExpression
            | ElementType::Binary
            | ElementType::DbPointer
    ) {
        return Ok(true);
    }
    if element.element_type() == ElementType::JavaScriptCodeWithScope {
        let bytes = element.value_bytes();
        let header = bytes
            .get(4..8)
            .ok_or_else(|| invalid("truncated code scope"))?;
        let size = u32::from_le_bytes(header.try_into().unwrap()) as usize;
        let scope = bytes
            .get(8 + size..)
            .ok_or_else(|| invalid("invalid code scope size"))?;
        return validate_document(
            bson::RawDocument::from_bytes(scope).map_err(|error| invalid(error.to_string()))?,
            depth + 2,
            preserve_duplicates,
            ordered_documents,
            schema_documents,
            false,
        );
    }
    validate_value(
        element
            .value()
            .map_err(|error| invalid(error.to_string()))?,
        depth,
        preserve_duplicates,
        ordered_documents,
        schema_documents,
    )
}

fn validate_value(
    value: bson::RawBsonRef<'_>,
    depth: usize,
    preserve_duplicates: bool,
    ordered_documents: &[&bson::RawDocument],
    schema_documents: &HashSet<usize>,
) -> io::Result<bool> {
    match value {
        bson::RawBsonRef::Document(document) => validate_document(
            document,
            depth + 1,
            preserve_duplicates,
            ordered_documents,
            schema_documents,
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
                    schema_documents,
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
            schema_documents,
            false,
        ),
        _ => Ok(true),
    }
}
