//! BSON values preserve payload bytes independently of UTF-8 validity.
use bson::{raw::RawBsonRef, spec::ElementType, Bson, Document, FieldName, RawDocument};
type Result<T> = std::result::Result<T, String>;

#[path = "codec_legacy.rs"]
mod legacy;

const REPLY_DEPTH: usize = 203;
fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

pub(super) fn decode(bytes: &[u8]) -> Result<Document> {
    document(RawDocument::from_bytes(bytes).map_err(error)?, 0)
}

pub(super) fn decode_fields(bytes: &[u8]) -> Result<Vec<(FieldName, Bson)>> {
    values(RawDocument::from_bytes(bytes).map_err(error)?, 0)
}

fn values(raw: &RawDocument, depth: usize) -> Result<Vec<(FieldName, Bson)>> {
    if depth > 200 {
        return Err("BSON depth exceeds 200".into());
    }
    let mut values = Vec::new();
    for element in raw.iter_elements() {
        let element = element.map_err(error)?;
        let key = FieldName::from(element.key_bytes());
        values.push((key, element_value(element, depth)?));
    }
    Ok(values)
}

pub(super) fn element_value(element: bson::raw::RawElement<'_>, depth: usize) -> Result<Bson> {
    let body = element.value_bytes();
    let value = if element.element_type() == ElementType::String {
        let declared = body.get(..4).ok_or("truncated string length")?;
        let len = i32::from_le_bytes(declared.try_into().unwrap());
        if len < 1 || body.len() != 4 + len as usize || body.last() != Some(&0) {
            return Err("invalid BSON string length or terminator".into());
        }
        Bson::from_string_bytes(body[4..body.len() - 1].to_vec())
    } else if let Some(value) = legacy::decode(element.element_type(), body, depth)? {
        value
    } else {
        match element.value().map_err(error)? {
            RawBsonRef::RegularExpression(regex) => Bson::RegularExpression(bson::Regex {
                pattern: regex.pattern.to_owned(),
                options: regex.options.to_owned(),
            }),
            RawBsonRef::Document(raw) => Bson::Document(document(raw, depth + 1)?),
            RawBsonRef::Array(_) => Bson::Array(values_from_array(body, depth + 1)?),
            RawBsonRef::JavaScriptCodeWithScope(code) => {
                Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                    code: code.code.to_owned(),
                    scope: document(code.scope, depth + 2)?,
                })
            }
            raw => raw.to_raw_bson().try_into().map_err(error)?,
        }
    };
    Ok(value)
}

pub(super) fn column_literal(value: &Bson, out: &mut Vec<u8>) -> Result<()> {
    write_element("", value, out, 0, 200)
}

fn document(raw: &RawDocument, depth: usize) -> Result<Document> {
    Ok(Document::from_source_fields(values(raw, depth)?))
}
fn values_from_array(bytes: &[u8], depth: usize) -> Result<Vec<Bson>> {
    Ok(
        values(RawDocument::from_bytes(bytes).map_err(error)?, depth)?
            .into_iter()
            .map(|(_, value)| value)
            .collect(),
    )
}

pub(super) fn encode(document: &Document) -> Result<Vec<u8>> {
    encode_with_limit(document, 200)
}

pub(super) fn encode_reply(document: &Document) -> Result<Vec<u8>> {
    // Cursor batches and write-error metadata wrap separately validated user
    // documents. Those reply containers do not consume the user depth limit.
    encode_with_limit(document, REPLY_DEPTH)
}

fn encode_with_limit(document: &Document, limit: usize) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    write_document(document, &mut output, 0, limit)?;
    Ok(output)
}

pub(super) fn encode_array(key: &str, values: &[Bson]) -> Result<Vec<u8>> {
    let mut output = vec![0; 4];
    output.push(ElementType::Array as u8);
    cstring(key, &mut output)?;
    write_array(values, &mut output, 1, 200)?;
    output.push(0);
    finish(&mut output, 0)?;
    Ok(output)
}

pub(super) fn value_size(value: &Bson) -> Result<usize> {
    value_size_with_limit(value, 200)
}

pub(super) fn reply_value_size(value: &Bson) -> Result<usize> {
    value_size_with_limit(value, REPLY_DEPTH)
}

fn value_size_with_limit(value: &Bson, limit: usize) -> Result<usize> {
    let mut output = Vec::new();
    write_value(value, &mut output, 0, limit)?;
    Ok(output.len())
}
fn cstring(value: impl AsRef<[u8]>, out: &mut Vec<u8>) -> Result<()> {
    let value = value.as_ref();
    if value.contains(&0) {
        return Err("BSON cstring contains NUL".into());
    }
    out.extend_from_slice(value);
    out.push(0);
    Ok(())
}
fn string(value: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let len = value
        .len()
        .checked_add(1)
        .and_then(|len| i32::try_from(len).ok())
        .ok_or("BSON string too large")?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(value);
    out.push(0);
    Ok(())
}
fn finish(out: &mut [u8], start: usize) -> Result<()> {
    let len = i32::try_from(out.len() - start).map_err(error)?;
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
    Ok(())
}
fn write_document(
    document: &Document,
    out: &mut Vec<u8>,
    depth: usize,
    limit: usize,
) -> Result<()> {
    if depth > limit {
        return Err(format!("BSON depth exceeds {limit}"));
    }
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    if let Some(fields) = document.reply_fields().filter(|_| limit == REPLY_DEPTH) {
        for (key, value) in fields {
            write_element(key, value, out, depth, limit)?;
        }
    } else {
        for (key, value) in document {
            write_element(key, value, out, depth, limit)?;
        }
    }
    out.push(0);
    finish(out, start)
}
fn write_element(
    key: impl AsRef<[u8]>,
    value: &Bson,
    out: &mut Vec<u8>,
    depth: usize,
    limit: usize,
) -> Result<()> {
    out.push(value.element_type() as u8);
    cstring(key, out)?;
    write_value(value, out, depth, limit)
}

fn write_array(values: &[Bson], out: &mut Vec<u8>, depth: usize, limit: usize) -> Result<()> {
    if depth > limit {
        return Err(format!("BSON depth exceeds {limit}"));
    }
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    for (index, value) in values.iter().enumerate() {
        write_element(index.to_string(), value, out, depth, limit)?;
    }
    out.push(0);
    finish(out, start)
}

fn write_value(value: &Bson, out: &mut Vec<u8>, depth: usize, limit: usize) -> Result<()> {
    match value {
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => {
            string(value.as_bytes(), out)?
        }
        Bson::RawString(value) => string(value, out)?,
        Bson::RawLegacy(value) => legacy::write(value, out, depth, limit)?,
        Bson::Document(doc) => write_document(doc, out, depth + 1, limit)?,
        Bson::Array(values) => write_array(values, out, depth + 1, limit)?,
        Bson::JavaScriptCodeWithScope(code) => {
            let start = out.len();
            out.extend_from_slice(&[0; 4]);
            string(code.code.as_bytes(), out)?;
            write_document(&code.scope, out, depth + 2, limit)?;
            finish(out, start)?;
        }
        Bson::RegularExpression(regex) => {
            cstring(&regex.pattern, out)?;
            cstring(&regex.options, out)?;
        }
        Bson::Double(value) => out.extend_from_slice(&value.to_le_bytes()),
        Bson::Int32(value) => out.extend_from_slice(&value.to_le_bytes()),
        Bson::Int64(value) => out.extend_from_slice(&value.to_le_bytes()),
        Bson::DateTime(value) => out.extend_from_slice(&value.timestamp_millis().to_le_bytes()),
        Bson::Timestamp(value) => {
            out.extend_from_slice(&value.increment.to_le_bytes());
            out.extend_from_slice(&value.time.to_le_bytes());
        }
        Bson::Decimal128(value) => out.extend_from_slice(&value.bytes()),
        Bson::ObjectId(value) => out.extend_from_slice(&value.bytes()),
        Bson::Boolean(value) => out.push(u8::from(*value)),
        Bson::Null | Bson::Undefined | Bson::MinKey | Bson::MaxKey => (),
        Bson::Binary(value) => {
            let length = i32::try_from(value.bytes.len()).map_err(error)?;
            let old = value.subtype == bson::spec::BinarySubtype::BinaryOld;
            let outer = length
                .checked_add(if old { 4 } else { 0 })
                .ok_or("BSON binary too large")?;
            out.extend_from_slice(&outer.to_le_bytes());
            out.push(u8::from(value.subtype));
            if old {
                out.extend_from_slice(&length.to_le_bytes());
            }
            out.extend_from_slice(&value.bytes);
        }
        value @ Bson::DbPointer(_) => {
            // DbPointer's fields are private. This scalar contains no raw strings.
            let bytes = bson::to_vec(&bson::doc! { "": value.clone() }).map_err(error)?;
            out.extend_from_slice(&bytes[6..bytes.len() - 1]);
        }
    }
    Ok(())
}
