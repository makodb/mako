use crate::error::{Error, Result};
use crate::{MAX_BSON_BYTES, MAX_MESSAGE_BYTES, MAX_WRITE_BATCH_SIZE};
use bson::{doc, Bson, DateTime, Document};

pub fn execute(command: &Document, connection_id: i64) -> Document {
    dispatch(command, connection_id).unwrap_or_else(|error| error.response())
}

fn dispatch(command: &Document, connection_id: i64) -> Result<Document> {
    let name = command
        .keys()
        .next()
        .ok_or_else(|| Error::bad_value("empty command"))?;
    validate_api(command)?;
    match name.as_str() {
        "hello" | "isMaster" | "ismaster" => {
            validate_fields(
                command,
                &[
                    name,
                    "helloOk",
                    "client",
                    "compression",
                    "saslSupportedMechs",
                    "speculativeAuthenticate",
                    "loadBalanced",
                    "backpressure",
                ],
            )?;
            if command.get_bool("loadBalanced").unwrap_or(false) {
                return Err(Error::unsupported(
                    "load-balanced topology is not implemented",
                ));
            }
            let mut response = doc! {
                "ok": 1.0,
                "isWritablePrimary": true,
                "helloOk": true,
                "minWireVersion": 0,
                "maxWireVersion": 25,
                "maxBsonObjectSize": MAX_BSON_BYTES as i32,
                "maxMessageSizeBytes": MAX_MESSAGE_BYTES as i32,
                "maxWriteBatchSize": MAX_WRITE_BATCH_SIZE as i32,
                "localTime": DateTime::now(),
                "connectionId": connection_id,
                "readOnly": false,
            };
            if name != "hello" {
                response.insert("ismaster", true);
            }
            // No sessions, compression, authentication mechanisms or replica-set
            // membership are advertised before their implementations exist.
            if command.contains_key("compression") {
                response.insert("compression", Vec::<Bson>::new());
            }
            if command.contains_key("saslSupportedMechs") {
                response.insert("saslSupportedMechs", Vec::<Bson>::new());
            }
            Ok(response)
        }
        "ping" => {
            validate_fields(command, &["ping"])?;
            Ok(doc! { "ok": 1.0 })
        }
        _ => Err(Error::new(
            59,
            "CommandNotFound",
            format!("no such command: '{name}'"),
        )),
    }
}

pub fn validate_fields(command: &Document, allowed: &[&str]) -> Result<()> {
    for key in command.keys() {
        validate_field_name(key, allowed)?;
    }
    validate_generic_fields(command)
}

pub(crate) fn validate_field_name(key: &str, allowed: &[&str]) -> Result<()> {
    const GENERIC: &[&str] = &[
        "$db",
        "$readPreference",
        "apiVersion",
        "apiStrict",
        "apiDeprecationErrors",
        "comment",
    ];
    if !allowed.contains(&key) && !GENERIC.contains(&key) {
        return Err(Error::new(
            40415,
            "IDLUnknownField",
            format!("unsupported field '{key}'"),
        ));
    }
    Ok(())
}

pub(crate) fn validate_generic_fields(command: &Document) -> Result<()> {
    if let Some(preference) = command.get("$readPreference") {
        let preference = preference
            .as_document()
            .ok_or_else(|| Error::new(14, "TypeMismatch", "$readPreference must be an object"))?;
        if preference.len() != 1
            || !matches!(
                preference.get_str("mode"),
                Ok("primary" | "primaryPreferred" | "secondary" | "secondaryPreferred" | "nearest")
            )
        {
            return Err(Error::unsupported(
                "read preference options are not implemented",
            ));
        }
    }
    if let Some(database) = command.get("$db") {
        if !matches!(database, Bson::String(value) if !value.is_empty()) {
            return Err(Error::new(
                14,
                "TypeMismatch",
                "$db must be a nonempty string",
            ));
        }
    } else {
        return Err(Error::new(40414, "IDLFailedToParse", "missing $db"));
    }
    Ok(())
}

pub(crate) fn validate_api(command: &Document) -> Result<()> {
    for option in ["apiStrict", "apiDeprecationErrors"] {
        if let Some(value) = command.get(option) {
            if !matches!(value, Bson::Boolean(_)) {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!("{option} must be a boolean"),
                ));
            }
            if !command.contains_key("apiVersion") {
                return Err(Error::new(
                    4886600,
                    "Location4886600",
                    format!("{option} requires apiVersion"),
                ));
            }
        }
    }
    if let Some(version) = command.get("apiVersion") {
        match version {
            Bson::String(value) if value == "1" => (),
            Bson::String(_) => {
                return Err(Error::new(
                    322,
                    "APIVersionError",
                    "only API version 1 is supported",
                ))
            }
            _ => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "apiVersion must be a string",
                ))
            }
        }
    }
    if command.get_bool("apiStrict") == Ok(true)
        && command
            .keys()
            .next()
            .is_some_and(|name| name == "renameCollection")
    {
        return Err(Error::new(
            323,
            "APIStrictError",
            "renameCollection is not in API Version 1",
        ));
    }
    Ok(())
}
