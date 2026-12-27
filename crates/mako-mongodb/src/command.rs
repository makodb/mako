use crate::error::{Error, Result};
use crate::{MAX_BSON_BYTES, MAX_MESSAGE_BYTES, MAX_WRITE_BATCH_SIZE};
use bson::{doc, Bson, DateTime, Document};

mod client_metadata;

pub(crate) fn bson_type_name(value: &Bson) -> &'static str {
    element_name(value.element_type())
}

pub(crate) fn element_name(kind: bson::spec::ElementType) -> &'static str {
    use bson::spec::ElementType::*;
    match kind {
        Double => "double",
        String => "string",
        EmbeddedDocument => "object",
        Array => "array",
        Binary => "binData",
        Undefined => "undefined",
        ObjectId => "objectId",
        Boolean => "bool",
        DateTime => "date",
        Null => "null",
        RegularExpression => "regex",
        DbPointer => "dbPointer",
        JavaScriptCode => "javascript",
        Symbol => "symbol",
        JavaScriptCodeWithScope => "javascriptWithScope",
        Int32 => "int",
        Timestamp => "timestamp",
        Int64 => "long",
        Decimal128 => "decimal",
        MinKey => "minKey",
        MaxKey => "maxKey",
    }
}

/// Optional flags retain their presence: omitted and explicit false are
/// different Stable API contracts for cursor continuation.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ApiParameters {
    version: Option<String>,
    strict: Option<bool>,
    deprecation_errors: Option<bool>,
}

impl ApiParameters {
    pub fn from_validated(command: &Document) -> Self {
        Self {
            version: command.get_str("apiVersion").ok().map(str::to_owned),
            strict: command.get_bool("apiStrict").ok(),
            deprecation_errors: command.get_bool("apiDeprecationErrors").ok(),
        }
    }

    pub fn validate_continuation(&self, command: &Document) -> Result<()> {
        let requested = Self::from_validated(command);
        if requested != *self {
            return Err(Error::new(
                347,
                "APIMismatchError",
                format!(
                    "API parameter mismatch: getMore used params {requested}, the cursor-creating command used {self}"
                ),
            ));
        }
        Ok(())
    }
}

impl std::fmt::Display for ApiParameters {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut fields = Vec::new();
        if let Some(version) = &self.version {
            fields.push(format!("apiVersion: {version:?}"));
        }
        if let Some(strict) = self.strict {
            fields.push(format!("apiStrict: {strict}"));
        }
        if let Some(errors) = self.deprecation_errors {
            fields.push(format!("apiDeprecationErrors: {errors}"));
        }
        if fields.is_empty() {
            formatter.write_str("{}")
        } else {
            write!(formatter, "{{ {} }}", fields.join(", "))
        }
    }
}

pub(crate) fn command_name(command: &Document) -> Result<&str> {
    match command.keys().next() {
        None => Ok(""),
        Some(name) => name.as_str().ok_or_else(|| unknown_command(name)),
    }
}

fn unknown_command(name: &bson::FieldName) -> Error {
    Error::from_bytes(
        59,
        "CommandNotFound",
        [b"no such command: '".as_slice(), name.as_bytes(), b"'"].concat(),
    )
}

pub fn execute(command: &Document, connection_id: i64) -> Document {
    execute_with_raw(command, None, false, connection_id)
}

pub(crate) fn execute_with_raw(
    command: &Document,
    raw: Option<&[u8]>,
    has_document_sequences: bool,
    connection_id: i64,
) -> Document {
    let _operation = match crate::operation::Scope::ensure(command, connection_id) {
        Ok(scope) => scope,
        Err(error) => return error.response(),
    };
    let name = match command_name(command) {
        Ok(name) => name,
        Err(error) => return error.response(),
    };
    if crate::operation_command::handles(name) {
        return crate::operation_command::execute(
            command,
            raw,
            has_document_sequences,
            name,
            false,
        )
        .unwrap_or_else(|error| error.response());
    }
    // The stateless wire harness has no engine to retain a runtime change.
    if name == "setParameter" {
        return Error::unsupported("setParameter requires a configured server engine").response();
    }
    if crate::feature_commands::COMMANDS
        .iter()
        .any(|(n, _, _)| *n == name)
    {
        return crate::feature_commands::execute(command, raw, name, has_document_sequences, None)
            .unwrap_or_else(|error| error.response());
    }
    if let Some((_, help)) = crate::cluster_parameters::COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
    {
        return crate::cluster_parameters::execute(command, raw, name, help, None)
            .unwrap_or_else(|error| error.response());
    }
    if matches!(name, "mapReduce" | "mapreduce") {
        return crate::document::map_reduce::execute(command, raw, has_document_sequences, None)
            .unwrap_or_else(|e| e.response());
    }
    if name == "applyOps" {
        return crate::document::apply_ops::execute(command, raw, has_document_sequences, None)
            .unwrap_or_else(|e| e.response());
    }
    if crate::authorization::AUTH_COMMANDS.contains(&name) {
        return crate::authorization::Connection::default()
            .execute(command, raw, name, None)
            .unwrap_or_else(|error| error.response());
    }
    if crate::authorization::COMMANDS.contains(&name) {
        return crate::authorization::execute(command, raw, name, None)
            .unwrap_or_else(|error| error.response());
    }
    if let Some((_, help)) = crate::search_index::COMMANDS
        .iter()
        .find(|(key, _)| *key == name)
    {
        return crate::search_index::execute(command, raw, name, help)
            .unwrap_or_else(|error| error.response());
    }
    if let Some(entry) = crate::server_admin::lookup(name) {
        return entry
            .execute(command, raw, has_document_sequences, None)
            .unwrap_or_else(|error| error.response());
    }
    if crate::connection_diagnostic::handles(name) {
        return crate::connection_diagnostic::execute(
            command,
            raw,
            has_document_sequences,
            name,
            &crate::parameters::Parameters::default(),
        )
        .unwrap_or_else(|error| error.response());
    }
    if let Some(entry) = crate::deployment_command::lookup(name) {
        return entry
            .execute(command, raw, has_document_sequences)
            .unwrap_or_else(|error| error.response());
    }
    dispatch(command, connection_id).unwrap_or_else(|error| error.response())
}

fn dispatch(command: &Document, connection_id: i64) -> Result<Document> {
    let name = command
        .keys()
        .next()
        .ok_or_else(|| Error::bad_value("empty command"))?;
    if !matches!(
        name.as_str(),
        Some("hello") | Some("isMaster") | Some("ismaster") | Some("ping")
    ) {
        return Err(unknown_command(name));
    }
    let request =
        crate::request_metadata::parse(&crate::request_fields::Fields::borrowed(command))?;
    let command = &request.command;
    crate::request_metadata::api(command)?;
    if let Some(preference) = command.get("$readPreference") {
        crate::read_metadata::read_preference(preference)?;
    }
    if name == "ping" {
        for key in command.keys() {
            crate::ddl_request::field(
                "ping",
                key,
                &["ping", "readConcern", "writeConcern", "maxTimeMS", "help"],
            )?;
        }
    }
    request
        .session
        .validate(name.as_str().expect("known handshake command"))?;
    crate::request_metadata::validate_database(&request.database)?;
    match name.as_str() {
        Some("hello") | Some("isMaster") | Some("ismaster") => {
            if let Some(client) = command.get("client") {
                client_metadata::validate(client)?;
            }
            let compressors = crate::compression::requested(command)?;
            crate::request_metadata::comment_size(command)?;
            // A modern hello probes for load balancing support. An ordinary
            // endpoint answers normally and signals its role by omitting serviceId.
            if name != "hello" && command.get_bool("loadBalanced").unwrap_or(false) {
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
            // The storage-backed context adds its session timeout. This
            // protocol-only endpoint has no session cache or persistence.
            if let Some(compressors) = compressors {
                crate::compression::append(&mut response, &compressors);
            }
            Ok(response)
        }
        Some("ping") => {
            crate::request_metadata::comment_size(command)?;
            Ok(doc! { "ok": 1.0 })
        }
        _ => Err(unknown_command(name)),
    }
}

pub fn validate_fields(command: &Document, allowed: &[&str]) -> Result<()> {
    for key in command.keys() {
        validate_field_name(key, allowed)?;
    }
    validate_generic_fields(command)
}

pub(crate) fn validate_field_name(key: impl AsRef<[u8]>, allowed: &[&str]) -> Result<()> {
    const GENERIC: &[&str] = &[
        "$db",
        "$readPreference",
        "apiVersion",
        "apiStrict",
        "apiDeprecationErrors",
        "comment",
    ];
    let key = key.as_ref();
    if key == b"$clusterTime" && crate::replica::active() {
        return Ok(());
    }
    if !allowed
        .iter()
        .chain(GENERIC)
        .chain(crate::session::FIELDS)
        .any(|name| name.as_bytes() == key)
    {
        let mut message = b"unsupported field '".to_vec();
        message.extend_from_slice(key);
        message.push(b'\'');
        return Err(Error::from_bytes(40415, "IDLUnknownField", message));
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
    validate_database_field(command)
}

/// Validate the database after the dispatcher has checked ordered routing metadata.
pub(crate) fn validate_database_field(command: &Document) -> Result<()> {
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
            .is_some_and(|name| name == "findandmodify")
    {
        return Err(Error::new(
            323,
            "APIStrictError",
            "Command invocation with name 'findandmodify' is not allowed in 'apiStrict' mode, use 'findAndModify' instead",
        ));
    }
    if command.get_bool("apiStrict") == Ok(true)
        && command.keys().next().is_some_and(|name| name == "distinct")
    {
        return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command distinct is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
    }
    if command.get_bool("apiStrict") == Ok(true)
        && command.keys().next().is_some_and(|name| {
            matches!(
                name.as_str(),
                Some(
                    "renameCollection"
                        | "planCacheClear"
                        | "planCacheListFilters"
                        | "planCacheSetFilter"
                        | "planCacheClearFilters"
                )
            )
        })
    {
        let name = command.keys().next().unwrap();
        let message = if name != "renameCollection" {
            format!("Provided apiStrict:true, but the command {name} is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.")
        } else {
            format!("{name} is not in API Version 1")
        };
        return Err(Error::new(323, "APIStrictError", message));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_hello_answers_a_load_balancing_probe_without_service_identity() {
        for requested in [true, false] {
            let request = doc! {"hello": 1, "loadBalanced": requested, "$db": "admin"};
            let response = execute(&request, 17);
            assert_eq!(response.get_f64("ok"), Ok(1.0));
            assert_eq!(response.get_bool("isWritablePrimary"), Ok(true));
            assert_eq!(response.get_i32("maxWireVersion"), Ok(25));
            assert_eq!(response.get_i64("connectionId"), Ok(17));
            assert!(!response.contains_key("serviceId"));
        }
    }
}
