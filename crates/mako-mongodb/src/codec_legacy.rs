//! Owned legacy payloads preserve bytes independently of UTF-8 validity.
use super::{document, error, finish, string, write_document, Result};
use bson::{oid::ObjectId, spec::ElementType, Bson, RawDocument, RawLegacy};

fn sized_string(bytes: &[u8], start: usize) -> Result<(&[u8], usize)> {
    let header = bytes
        .get(start..start + 4)
        .ok_or("truncated string length")?;
    let length = i32::from_le_bytes(header.try_into().unwrap());
    if length < 1 {
        return Err("invalid BSON string length".into());
    }
    let end = start + 4 + length as usize;
    let value = bytes.get(start + 4..end).ok_or("truncated string")?;
    if value.last() != Some(&0) {
        return Err("invalid BSON string terminator".into());
    }
    Ok((&value[..value.len() - 1], end))
}

pub(super) fn decode(kind: ElementType, bytes: &[u8], depth: usize) -> Result<Option<Bson>> {
    let raw = match kind {
        ElementType::JavaScriptCode | ElementType::Symbol => {
            let (value, end) = sized_string(bytes, 0)?;
            if end != bytes.len() {
                return Err("invalid BSON legacy string size".into());
            }
            if std::str::from_utf8(value).is_ok() {
                return Ok(None);
            }
            if kind == ElementType::Symbol {
                RawLegacy::Symbol(value.to_vec())
            } else {
                RawLegacy::JavaScriptCode(value.to_vec())
            }
        }
        ElementType::RegularExpression => {
            let first = bytes
                .iter()
                .position(|byte| *byte == 0)
                .ok_or("unterminated regex")?;
            let pattern = &bytes[..first];
            let options = bytes.get(first + 1..).ok_or("truncated regex options")?;
            if options.last() != Some(&0) || options[..options.len() - 1].contains(&0) {
                return Err("invalid BSON regex options".into());
            }
            let options = &options[..options.len() - 1];
            if std::str::from_utf8(pattern).is_ok() && std::str::from_utf8(options).is_ok() {
                return Ok(None);
            }
            RawLegacy::RegularExpression {
                pattern: pattern.to_vec(),
                options: options.to_vec(),
            }
        }
        ElementType::JavaScriptCodeWithScope => {
            let total = bytes.get(..4).ok_or("truncated code scope")?;
            if i32::from_le_bytes(total.try_into().unwrap()) as usize != bytes.len() {
                return Err("invalid BSON code scope size".into());
            }
            let (code, end) = sized_string(bytes, 4)?;
            let scope = document(
                RawDocument::from_bytes(&bytes[end..]).map_err(error)?,
                depth + 2,
            )?;
            return Ok(Some(match String::from_utf8(code.to_vec()) {
                Ok(code) => {
                    Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope { code, scope })
                }
                Err(error) => Bson::RawLegacy(Box::new(RawLegacy::JavaScriptCodeWithScope {
                    code: error.into_bytes(),
                    scope,
                })),
            }));
        }
        ElementType::DbPointer => {
            let (namespace, end) = sized_string(bytes, 0)?;
            let id = ObjectId::from_bytes(
                bytes
                    .get(end..)
                    .ok_or("truncated DBPointer")?
                    .try_into()
                    .map_err(error)?,
            );
            if std::str::from_utf8(namespace).is_ok() {
                return Ok(None);
            }
            RawLegacy::DbPointer {
                namespace: namespace.to_vec(),
                id,
            }
        }
        ElementType::Binary => {
            let header = bytes.get(..5).ok_or("truncated binary header")?;
            let length = i32::from_le_bytes(header[..4].try_into().unwrap());
            if length < 0 || length as usize != bytes.len() - 5 {
                return Err("invalid BSON binary size".into());
            }
            if header[4] != 2 {
                return Ok(None);
            }
            let payload = &bytes[5..];
            if payload.len() >= 4
                && i32::from_le_bytes(payload[..4].try_into().unwrap()) as i64
                    == payload.len() as i64 - 4
            {
                return Ok(None);
            }
            RawLegacy::BinaryOld(payload.to_vec())
        }
        _ => return Ok(None),
    };
    Ok(Some(Bson::RawLegacy(Box::new(raw))))
}

pub(super) fn write(
    value: &RawLegacy,
    out: &mut Vec<u8>,
    depth: usize,
    limit: usize,
) -> Result<()> {
    match value {
        RawLegacy::JavaScriptCode(bytes) | RawLegacy::Symbol(bytes) => string(bytes, out)?,
        RawLegacy::RegularExpression { pattern, options } => {
            for bytes in [pattern, options] {
                if bytes.contains(&0) {
                    return Err("BSON regex cstring contains NUL".into());
                }
                out.extend_from_slice(bytes);
                out.push(0);
            }
        }
        RawLegacy::JavaScriptCodeWithScope { code, scope } => {
            let start = out.len();
            out.extend_from_slice(&[0; 4]);
            string(code, out)?;
            write_document(scope, out, depth + 2, limit)?;
            finish(out, start)?;
        }
        RawLegacy::DbPointer { namespace, id } => {
            string(namespace, out)?;
            out.extend_from_slice(&id.bytes());
        }
        RawLegacy::BinaryOld(bytes) => {
            out.extend_from_slice(&i32::try_from(bytes.len()).map_err(error)?.to_le_bytes());
            out.push(2);
            out.extend_from_slice(bytes);
        }
    }
    Ok(())
}
