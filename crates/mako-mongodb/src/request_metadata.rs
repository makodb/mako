//! Generic request parsing before typed command fields and session attachment.
use crate::{
    ddl_request::{missing, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::{Field, Fields},
    session::{Id, Metadata},
};
use bson::{spec::BinarySubtype, Bson, Document};
use std::collections::HashSet;

pub(crate) const FIELDS: &[&str] = &[
    "$db",
    "$readPreference",
    "$clusterTime",
    "clientOperationKey",
    "stmtId",
    "apiVersion",
    "apiStrict",
    "apiDeprecationErrors",
    "comment",
    "help",
    "maxTimeMS",
    "readConcern",
    "writeConcern",
    "lsid",
    "txnNumber",
    "txnRetryCounter",
    "autocommit",
    "startTransaction",
    "startOrContinueTransaction",
    "coordinator",
];

pub(crate) struct Request {
    pub session: Metadata,
    pub command: Document,
    pub database: Vec<u8>,
}

/// BasicCommand reads the first occurrence of its own options. Generic fields
/// still use ordered IDL validation, including their null and duplicate rules.
pub(crate) fn parse_legacy(fields: &Fields<'_>) -> Result<Request> {
    let mut request = parse_fields(fields, true)?;
    // IDL skips null optional occurrences, but BasicCommand subsequently reads
    // the first original database element after generic validation succeeds.
    if let Some(field) = fields.0.iter().find(|field| field.name == "$db") {
        if field.is_null() {
            return Err(Error::new(
                13111,
                "Location13111",
                format!(
                    "wrong type for field ($db) {} != string",
                    crate::command::bson_type_name(&field.value)
                ),
            ));
        }
    }
    let mut seen = HashSet::new();
    for field in &fields.0 {
        if (field.name == "stmtId" || !known_field(field.name.as_str(), true))
            && seen.insert(&field.name)
        {
            request
                .command
                .insert(&field.name, field.value.as_ref().clone());
        }
    }
    Ok(request)
}

pub(crate) fn parse(fields: &Fields<'_>) -> Result<Request> {
    parse_fields(fields, false)
}

fn known_field(name: Option<&str>, legacy: bool) -> bool {
    name.is_some_and(|name| {
        FIELDS.contains(&name) || (legacy && matches!(name, "$configTime" | "$topologyTime"))
    })
}

fn parse_fields(fields: &Fields<'_>, legacy: bool) -> Result<Request> {
    let mut session = Metadata::default();
    let mut seen = HashSet::new();
    let mut command = Document::new();
    let mut database = None;
    for field in &fields.0 {
        let key = field.name.as_str();
        let value = field.value.as_ref();
        if !known_field(key, legacy) || key == Some("stmtId") {
            command.insert(&field.name, value.clone());
            continue;
        }
        if field.is_null()
            && !matches!(
                key,
                Some("comment")
                    | Some("maxTimeMS")
                    | Some("writeConcern")
                    | Some("$readPreference")
            )
        {
            continue;
        }
        let path = format!("request.{}", field.name);
        // IDL checks an element's BSON type before its duplicate bit, then
        // deserializes nested structures and validates the resulting value.
        match key {
            Some("$db") => {
                value
                    .as_string_bytes()
                    .ok_or_else(|| wrong_type(&path, value, "string"))?;
            }
            Some("clientOperationKey") => {
                crate::session::binary(&path, value, BinarySubtype::Uuid)?;
            }
            Some("$clusterTime") | Some("lsid") | Some("readConcern") => {
                if !matches!(value, Bson::Document(_)) {
                    return Err(wrong_type(&path, value, "object"));
                }
            }
            Some("$configTime" | "$topologyTime") if !matches!(value, Bson::Timestamp(_)) => {
                return Err(wrong_type(&path, value, "timestamp"));
            }
            _ => session.parse_field(key.expect("recognized metadata field"), value, true)?,
        }
        field.check_duplicate(&mut seen, "request")?;
        match key {
            Some("$db") => {
                let bytes = value
                    .as_string_bytes()
                    .ok_or_else(|| wrong_type(&path, value, "string"))?;
                database_name(bytes)?;
                database = Some(bytes.to_vec());
            }
            Some("clientOperationKey") => {
                crate::session::uuid(&path, value)?;
            }
            Some("$clusterTime") => {
                cluster_time(&field.document(&path)?, &path)?;
            }
            Some("lsid") => session.id = Some(Id::parse_ordered(&field.document(&path)?, &path)?),
            _ => (),
        }
        command.insert(&field.name, value.clone());
    }
    Ok(Request {
        session,
        command,
        database: database.ok_or_else(|| missing("request.$db"))?,
    })
}

pub(crate) fn database_name(bytes: &[u8]) -> Result<()> {
    let length = bytes
        .iter()
        .position(|byte| *byte == b'.')
        .unwrap_or(bytes.len());
    if length > 63 {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("db name must be at most 63 characters, found: {length}"),
        ));
    }
    if bytes.contains(&0) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespace cannot have embedded null characters",
        ));
    }
    if bytes.contains(&b'.') {
        let mut message = b"'.' is an invalid character in a db name: ".to_vec();
        message.extend_from_slice(bytes);
        return Err(Error::from_bytes(73, "InvalidNamespace", message));
    }
    Ok(())
}

pub(crate) fn cluster_time(fields: &Fields<'_>, path: &str) -> Result<()> {
    let mut seen = HashSet::new();
    let mut timestamp = false;
    for field in &fields.0 {
        let key = field.name.as_str();
        if field.is_null() && matches!(key, Some("clusterTime") | Some("signature")) {
            continue;
        }
        let field_path = format!("{path}.{}", field.name);
        match key {
            Some("clusterTime") if !matches!(*field.value, Bson::Timestamp(_)) => {
                return Err(wrong_type(&field_path, &field.value, "timestamp"))
            }
            Some("signature") if !matches!(*field.value, Bson::Document(_)) => {
                return Err(wrong_type(&field_path, &field.value, "object"))
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, path)?;
        let path = field_path;
        match key {
            Some("clusterTime") => {
                if !matches!(*field.value, Bson::Timestamp(_)) {
                    return Err(wrong_type(&path, &field.value, "timestamp"));
                }
                timestamp = true;
            }
            Some("signature") => signature(&field.document(&path)?, &path)?,
            _ => (),
        }
    }
    if !timestamp {
        return Err(missing(&format!("{path}.clusterTime")));
    }
    Ok(())
}

fn signature(fields: &Fields<'_>, path: &str) -> Result<()> {
    let mut seen = HashSet::new();
    let (mut hash, mut key_id) = (false, false);
    for field in &fields.0 {
        let key = field.name.as_str();
        if field.is_null() && matches!(key, Some("hash") | Some("keyId")) {
            continue;
        }
        let field_path = format!("{path}.{}", field.name);
        match key {
            Some("hash") => {
                crate::session::binary(&field_path, &field.value, BinarySubtype::Generic)?;
            }
            Some("keyId")
                if !matches!(
                    *field.value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) =>
            {
                return Err(wrong_types(
                    &field_path,
                    &field.value,
                    "decimal, long, int, double",
                ))
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, path)?;
        let path = field_path;
        match key {
            Some("hash") => {
                crate::session::binary(&path, &field.value, BinarySubtype::Generic)?;
                hash = true;
            }
            Some("keyId") => {
                if !matches!(
                    *field.value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) {
                    return Err(wrong_types(
                        &path,
                        &field.value,
                        "decimal, long, int, double",
                    ));
                }
                key_id = true;
            }
            _ => (),
        }
    }
    if !hash {
        return Err(missing(&format!("{path}.hash")));
    }
    if !key_id {
        return Err(missing(&format!("{path}.keyId")));
    }
    Ok(())
}

pub(crate) fn optional_field<'a, 'b>(fields: &'a Fields<'b>, name: &str) -> Option<&'a Field<'b>> {
    fields
        .0
        .iter()
        .find(|field| field.name == name && !field.is_null())
}

pub(crate) fn api(command: &Document) -> Result<()> {
    let version = command.get("apiVersion").and_then(Bson::as_string_bytes);
    if version.is_none()
        && ["apiStrict", "apiDeprecationErrors"]
            .iter()
            .any(|key| command.get_bool(key).is_ok())
    {
        return Err(Error::new(
            4886600,
            "Location4886600",
            "Provided apiStrict and/or apiDeprecationErrors without passing apiVersion",
        ));
    }
    match version {
        None | Some(b"1") => Ok(()),
        Some(b"2") => Err(Error::new(
            322,
            "APIVersionError",
            "Cannot accept API version 2",
        )),
        Some(_) => Err(Error::new(
            322,
            "APIVersionError",
            "API version must be \"1\"",
        )),
    }
}

pub(crate) fn validate_database(database: &[u8]) -> Result<()> {
    if database.is_empty() || database.iter().any(|byte| b" /\\\"".contains(byte)) {
        let mut message = b"Invalid database name: '".to_vec();
        message.extend_from_slice(database);
        message.push(b'\'');
        return Err(Error::from_bytes(73, "InvalidNamespace", message));
    }
    Ok(())
}

/// The command envelope has extra room, but an owned comment is a separate
/// internal BSON object with its own size limit. Run after typed validation.
pub(crate) fn comment_size(command: &Document) -> Result<()> {
    let Some(value) = command.get("comment") else {
        return Ok(());
    };
    let bytes = match value {
        Bson::String(value) => value.len() + 5,
        Bson::RawString(value) => value.len() + 5,
        Bson::Binary(value) => {
            value.bytes.len()
                + 5
                + if value.subtype == BinarySubtype::BinaryOld {
                    4
                } else {
                    0
                }
        }
        _ => crate::codec::value_size(value)?,
    };
    // BSON document header/EOO and the type, key and key terminator.
    let size = 14 + bytes;
    let maximum = crate::MAX_BSON_BYTES + 16 * 1024;
    if size > maximum {
        return Err(crate::wire_bson::oversized(
            size,
            maximum,
            Some((b"comment", value)),
        ));
    }
    Ok(())
}
