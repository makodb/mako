//! Mongos consumes version metadata before forwarding the body. The embedded
//! shard reads the authoritative routing table in the operation's transaction.
use crate::{
    ddl_request::{missing, wrong_type},
    error::{Error, Result},
};
use bson::{Bson, Document, RawDocument};

pub(crate) fn validate_fields(request: &super::Request<'_>, name: &str, typed: bool) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for field in request.fields.0.iter().skip(1) {
        let key = field.name.as_str();
        if key.is_some_and(|k| crate::request_metadata::FIELDS.contains(&k)) {
            continue;
        }
        if typed {
            if !super::active() {
                return Err(crate::ddl_request::unknown(name, &field.name));
            }
            field.check_duplicate(&mut seen, name)?;
        }
        if super::active() && (key == Some(name) || (!typed && !seen.insert(&field.name))) {
            return Err(duplicate(&field.name));
        }
    }
    Ok(())
}

fn duplicate(name: &bson::FieldName) -> Error {
    Error::new(
        9,
        "FailedToParse",
        format!("Parsed command object contains duplicate top level key: {name}"),
    )
}

pub(crate) fn check_top_level(fields: &crate::request_fields::Fields<'_>) -> Result<()> {
    let mut keys = std::collections::HashSet::new();
    for field in &fields.0 {
        if !keys.insert(&field.name) {
            return Err(duplicate(&field.name));
        }
    }
    Ok(())
}

fn shard_version(value: &Bson) -> Result<()> {
    let fields = match value {
        Bson::Document(fields) => fields,
        // BSONObj accepts array fields as objects with numeric field names.
        Bson::Array(_) => return Err(missing("ShardVersion.e")),
        _ => {
            return Err(Error::new(
                10065,
                "Location10065",
                "invalid parameter: expected an object (shardVersion)",
            ))
        }
    };
    for (k, v) in fields {
        if matches!(v, Bson::Null | Bson::Undefined) {
            continue;
        }
        match k.as_str() {
            Some("e") if !matches!(v, Bson::ObjectId(_)) => {
                return Err(wrong_type("ShardVersion.e", v, "objectId"))
            }
            Some(field @ ("t" | "v" | "i")) if !matches!(v, Bson::Timestamp(_)) => {
                return Err(wrong_type(&format!("ShardVersion.{field}"), v, "timestamp"))
            }
            _ => {}
        }
    }
    required(fields, "ShardVersion", &["e", "t", "v"])
}

fn database_version(value: &Bson) -> Result<()> {
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Ok(());
    }
    let fields = value
        .as_document()
        .ok_or_else(|| wrong_type("request.databaseVersion", value, "object"))?;
    for (k, v) in fields {
        if matches!(v, Bson::Null | Bson::Undefined) {
            continue;
        }
        match k.as_str() {
            Some("uuid") => {
                crate::session::uuid("DatabaseVersion.uuid", v)?;
            }
            Some("lastMod") if !matches!(v, Bson::Int32(_)) => {
                return Err(wrong_type("DatabaseVersion.lastMod", v, "int"))
            }
            Some("timestamp") if !matches!(v, Bson::Timestamp(_)) => {
                return Err(wrong_type("DatabaseVersion.timestamp", v, "timestamp"))
            }
            _ => {}
        }
    }
    required(fields, "DatabaseVersion", &["lastMod", "timestamp"])
}

fn required(fields: &Document, path: &str, keys: &[&str]) -> Result<()> {
    for key in keys {
        if matches!(fields.get(*key), None | Some(Bson::Null | Bson::Undefined)) {
            return Err(missing(&format!("{path}.{key}")));
        }
    }
    Ok(())
}

pub(crate) struct Forwarded {
    pub command: Document,
    pub raw: Option<Vec<u8>>,
}

const CONSUMED: &[&str] = &[
    "shardVersion",
    "databaseVersion",
    "allowImplicitCollectionCreation",
    "mayBypassWriteBlocking",
];

pub(crate) fn forward(
    name: &str,
    command: &Document,
    raw: Option<&[u8]>,
) -> Result<Option<Forwarded>> {
    if !super::active()
        || !CONSUMED.iter().any(|k| command.contains_key(*k))
        || !super::catalog::recognized(super::canonical(name))
    {
        return Ok(None);
    }
    for (k, v) in command {
        match k.as_str() {
            Some("shardVersion") => shard_version(v)?,
            Some("databaseVersion") => database_version(v)?,
            // The router accepts this flag but it never grants privileges.
            Some("mayBypassWriteBlocking") if !matches!(v, Bson::Boolean(_)) => {
                return Err(Error::new(
                    13111,
                    "Location13111",
                    format!(
                        "wrong type for field (mayBypassWriteBlocking) {} != bool",
                        crate::command::bson_type_name(v)
                    ),
                ))
            }
            _ => {}
        }
    }
    let mut body = command.clone();
    for key in CONSUMED {
        body.remove(*key);
    }
    Ok(Some(Forwarded {
        command: body,
        raw: raw.map(forward_raw).transpose()?,
    }))
}

// Retain element order, duplicate fields, and document sequence boundaries
// for IDL validation. Re-encoding the parsed document loses that information.
fn forward_raw(bytes: &[u8]) -> Result<Vec<u8>> {
    let raw = RawDocument::from_bytes(bytes).map_err(|e| Error::bad_value(e.to_string()))?;
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0; 4]);
    for element in raw.iter_elements() {
        let element = element.map_err(|e| Error::bad_value(e.to_string()))?;
        if !CONSUMED
            .iter()
            .any(|name| name.as_bytes() == element.key_bytes())
        {
            out.push(element.element_type() as u8);
            out.extend_from_slice(element.key_bytes());
            out.push(0);
            out.extend_from_slice(element.value_bytes());
        }
    }
    out.push(0);
    let length = (out.len() as i32).to_le_bytes();
    out[..4].copy_from_slice(&length);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forwarding_preserves_duplicate_fields_and_payloads() {
        let source = Document::from_reply_fields(vec![
            ("ping".into(), 1.into()),
            ("x".into(), 1.into()),
            ("databaseVersion".into(), Bson::Null),
            ("x".into(), 2.into()),
            ("comment".into(), bson::doc! {"shardVersion":{}}.into()),
        ]);
        let bytes = crate::codec::encode_reply(&source).unwrap();
        let forwarded = forward_raw(&bytes).unwrap();
        let mut expected = crate::codec::decode_fields(&bytes).unwrap();
        expected.remove(2);
        assert_eq!(crate::codec::decode_fields(&forwarded).unwrap(), expected);
    }
}
