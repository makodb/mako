//! The distinct command returns a bounded BSON set, with index projections
//! retaining the distinction between missing, null and undefined values.
use crate::{
    error::{Error, Result},
    hint::Hint,
    index_catalog::Target,
    query::Query,
};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};
use std::time::{Duration, Instant};

#[path = "distinct_scan.rs"]
mod scan;
#[path = "distinct_values.rs"]
mod values;

pub(crate) fn target(command: &Document) -> Result<Target> {
    if let Some(value) = command.get("maxTimeMS") {
        max_time(value)?;
    }
    if command.contains_key("writeConcern") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Command does not support writeConcern",
        ));
    }
    crate::command::validate_generic_fields(command)?;
    let value = command.get("distinct").expect("command name");
    match value {
        Bson::String(name) | Bson::Symbol(name) => {
            let database = command.get_str("$db").unwrap_or("");
            let message = if name.is_empty() {
                Some(format!("Invalid namespace specified '{database}'"))
            } else if name.starts_with('.') {
                Some(format!("Collection names cannot start with '.': {name}"))
            } else if name.contains(['$', '\0']) {
                Some(format!(
                    "Invalid collection name specified '{database}.{name}'"
                ))
            } else {
                None
            };
            if let Some(message) = message {
                return Err(Error::new(73, "InvalidNamespace", message));
            }
            Ok(Target::Name(name.clone()))
        }
        Bson::Binary(value) if value.subtype == BinarySubtype::Uuid => {
            let bytes = value.bytes.as_slice().try_into().map_err(|_| {
                Error::new(207, "InvalidUUID", "collection UUID must contain 16 bytes")
            })?;
            Ok(Target::Uuid(Uuid::from_bytes(bytes)))
        }
        _ => Err(Error::new(
            73,
            "InvalidNamespace",
            format!("collection name has invalid type {}", type_name(value)),
        )),
    }
}

pub(crate) fn help_requested(command: &Document) -> Result<bool> {
    match command.get("help") {
        None | Some(Bson::Null | Bson::Undefined) => Ok(false),
        Some(Bson::Boolean(value)) => Ok(*value),
        Some(value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_))) =>
            Ok(crate::compare::compare(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal),
        Some(value) => Err(Error::new(14, "TypeMismatch", format!("BSON field 'request.help' is the wrong type '{}', expected types '[long, double, decimal, bool, int']", type_name(value)))),
    }
}

pub(crate) struct Request<'a> {
    key: &'a str,
    path: Vec<String>,
    query: Query,
    empty_query: bool,
    hint: Hint,
    collation: Option<&'a Document>,
    deadline: Option<Instant>,
}

fn type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) | Bson::RawString(_) => "string",
        Bson::Document(_) => "object",
        Bson::Array(_) => "array",
        Bson::Binary(_) => "binData",
        Bson::Undefined => "undefined",
        Bson::ObjectId(_) => "objectId",
        Bson::Boolean(_) => "bool",
        Bson::DateTime(_) => "date",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::DbPointer(_) => "dbPointer",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::Symbol(_) => "symbol",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Timestamp(_) => "timestamp",
        Bson::Int64(_) => "long",
        Bson::Decimal128(_) => "decimal",
        Bson::MinKey => "minKey",
        Bson::MaxKey => "maxKey",
    }
}

fn wrong_type(field: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{field}' is the wrong type '{}', expected type '{expected}'",
            type_name(value)
        ),
    )
}

fn object<'a>(field: &str, value: &'a Bson) -> Result<Option<&'a Document>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::Document(value) => Ok(Some(value)),
        value => Err(wrong_type(
            &format!("distinctCommandRequest.{field}"),
            value,
            "object",
        )),
    }
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document, context: &crate::expression::Context) -> Result<Self> {
        let mut key = None;
        let mut query = None;
        let mut collation = None;
        let mut hint = Hint::None;
        let mut deadline = None;
        for (field, value) in command {
            if crate::command::validate_field_name(
                field,
                &[
                    "distinct",
                    "key",
                    "query",
                    "collation",
                    "hint",
                    "querySettings",
                    "mirrored",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "$queryOptions",
                    "help",
                    "sampleId",
                    "encryptionInformation",
                ],
            )
            .is_err()
            {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field 'distinctCommandRequest.{field}' is an unknown field."),
                ));
            }
            match field.as_str() {
                "key" => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::String(value) => key = Some(value.as_str()),
                    _ => return Err(wrong_type("distinctCommandRequest.key", value, "string")),
                },
                "query" => query = object(field, value)?,
                "collation" => collation = object(field, value)?,
                "hint" => {
                    hint = Hint::parse(Some(value)).map_err(|_| {
                        Error::new(9, "FailedToParse", "Hint must be a string or an object")
                    })?
                }
                "mirrored" if !matches!(value, Bson::Boolean(_)) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Field 'mirrored' should be a boolean value, but found: {}",
                            type_name(value)
                        ),
                    ));
                }
                "maxTimeMS" => {
                    let millis = max_time(value)?;
                    if millis != 0 {
                        deadline = Some(Instant::now() + Duration::from_millis(millis));
                    }
                }
                "$queryOptions" if !matches!(value, Bson::Document(_)) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "\"$queryOptions\" had the wrong type. Expected object, found {}",
                            type_name(value)
                        ),
                    ));
                }
                "sampleId" | "encryptionInformation" => {
                    return Err(Error::unsupported(format!("{field} is not implemented")))
                }
                _ => (),
            }
        }
        let key = key.ok_or_else(|| {
            Error::new(
                40414,
                "IDLFailedToParse",
                "BSON field 'distinctCommandRequest.key' is missing but a required field",
            )
        })?;
        if command
            .get("querySettings")
            .is_some_and(|value| !matches!(value, Bson::Null | Bson::Undefined))
        {
            return Err(Error::new(
                7923000,
                "Location7923000",
                "BSON field 'querySettings' is an unknown field",
            ));
        }
        if key.contains('\0') {
            return Err(Error::new(
                31032,
                "Location31032",
                "Key field cannot contain an embedded null byte",
            ));
        }
        let collation = collation.filter(|spec| !spec.is_empty());
        if let Some(spec) = collation {
            for field in ["locale", "version"] {
                if let Some(value) = spec.get(field) {
                    if !matches!(value, Bson::Null | Bson::Undefined | Bson::String(_)) {
                        return Err(wrong_type(&format!("collation.{field}"), value, "string"));
                    }
                }
            }
            crate::collation::binary(spec)?;
        }
        let empty = Document::new();
        let query_doc = query.unwrap_or(&empty);
        let mut query = Query::parse_with_context(query_doc, context, false).map_err(|mut error| {
            if error.code == 2 && error.message.starts_with(b"unknown top level operator: ") {
                error.message.extend_from_slice(b". If you have a field name that starts with a '$' symbol, consider using $getField or $setField.");
            }
            error
        })?;
        if let Some(value) = command.get("readConcern") {
            read_concern(value)?;
        }
        let path = path(key)?;
        hint.natural_direction()?;
        if query.uses_expression() && !hint.secondary() {
            let bounded =
                hint.natural_direction()?.is_none() && query.identifier_bounds()?.is_some();
            query.prepare_expression_constants(bounded);
        }
        Ok(Self {
            key,
            path,
            query,
            empty_query: query_doc.is_empty(),
            hint,
            collation,
            deadline,
        })
    }

    fn check_deadline(&self) -> Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(Error::new(
                50,
                "MaxTimeMSExpired",
                "operation exceeded time limit",
            ));
        }
        Ok(())
    }

    fn plan_error(&self, error: Error, database: &str, collection: &str) -> Error {
        error.with_plan_context(|| {
            crate::query::PlanContext {
                collation: self.collation,
                ..crate::query::PlanContext::new(database, collection, &self.query)
            }
            .format()
        })
    }
}

fn path(key: &str) -> Result<Vec<String>> {
    crate::expression::field_path(key).map_err(|error| {
        let message = match error.code {
            40352 => "FieldPath cannot be constructed with empty string".to_owned(),
            40353 => "FieldPath must not end with a '.'.".to_owned(),
            15998 => "FieldPath field names may not be empty strings.".to_owned(),
            16410 => format!(
                "FieldPath field names may not start with '$', given '{}'.",
                key.split('.')
                    .find(|part| part.starts_with('$')
                        && !matches!(
                            *part,
                            "$ref"
                                | "$id"
                                | "$db"
                                | "$sortKey"
                                | "$recordId"
                                | "$searchScore"
                                | "$searchSortValues"
                        ))
                    .unwrap_or("")
            ),
            _ => return error,
        };
        let error = Error::new(error.code, error.name, message);
        if matches!(error.code, 15998 | 16410) {
            error.with_context(
                "Consider using $getField or $setField for a field path with '.' or '$'.",
            )
        } else {
            error
        }
    })
}

fn max_time(value: &Bson) -> Result<u64> {
    let count = crate::key::numeric_i64(value)?
        .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
    if count < 0 || count > i64::from(i32::MAX) {
        return Err(Error::bad_value(format!(
            "{count} value for maxTimeMS is out of range [0, 2147483647]"
        )));
    }
    if matches!(value, Bson::Double(_)) && crate::key::numeric_integer(value)? != Some(count) {
        return Err(Error::bad_value("maxTimeMS has non-integral value"));
    }
    Ok(count as u64)
}

fn read_concern(value: &Bson) -> Result<()> {
    let concern = match value {
        Bson::Document(concern) => concern,
        Bson::Null | Bson::Undefined => {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "\"readConcern\" had the wrong type. Expected object, found {}",
                    type_name(value)
                ),
            ))
        }
        value => return Err(wrong_type("request.readConcern", value, "object")),
    };
    for (field, value) in concern {
        if field != "level" {
            return Err(Error::unsupported(format!(
                "readConcern.{field} is not implemented"
            )));
        }
        match value {
            Bson::Null | Bson::Undefined => (),
            Bson::String(level) => match level.as_str() {
                "local" | "available" | "majority" => (),
                "snapshot" => {
                    return Err(Error::new(
                        123,
                        "NotAReplicaSet",
                        "node needs to be a replica set member to use readConcern: snapshot",
                    ))
                }
                "linearizable" => {
                    return Err(Error::new(
                        123,
                        "NotAReplicaSet",
                        "node needs to be a replica set member to use read concern",
                    ))
                }
                _ => return Err(Error::bad_value("unknown readConcern level")),
            },
            value => return Err(wrong_type("readConcern.level", value, "string")),
        }
    }
    Ok(())
}
