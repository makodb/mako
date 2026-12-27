//! Index catalog requests. Namespace parsing follows the option parser, while
//! optional build flags validate their type and Stable API status in field order.
use crate::command::{validate_field_name, validate_generic_fields};
use crate::error::{Error, Result};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};
use std::cmp::Ordering;

pub(crate) enum Target {
    Name(String),
    Uuid(Uuid),
}

pub(crate) struct Request {
    pub target: Target,
    pub batch_size: usize,
    pub build_info: bool,
}

impl Request {
    pub fn parse(command: &Document) -> Result<Self> {
        validate_read_concern_type(command)?;
        let mut batch_size = usize::MAX;
        let mut build_uuid = false;
        let mut build_info = false;
        for (field, value) in command {
            validate_field_name(
                field,
                &[
                    "listIndexes",
                    "cursor",
                    "includeBuildUUIDs",
                    "includeIndexBuildInfo",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "help",
                ],
            )?;
            match field.as_str() {
                Some("cursor") => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::Document(options) => {
                        batch_size = crate::document::cursor_batch_size(options, usize::MAX)?;
                    }
                    _ => return Err(type_error(field, "object")),
                },
                Some("includeBuildUUIDs") | Some("includeIndexBuildInfo") => {
                    if let Some(flag) = optional_bool(field, value)? {
                        if command.get_bool("apiStrict") == Ok(true) {
                            return Err(Error::new(
                                323,
                                "APIStrictError",
                                format!("BSON field 'listIndexes.{field}' is not allowed with apiStrict:true."),
                            ));
                        }
                        if field == "includeBuildUUIDs" {
                            build_uuid = flag;
                        } else {
                            build_info = flag;
                        }
                    }
                }
                _ => (),
            }
        }
        validate_generic_fields(command)?;
        let target = match command.get("listIndexes") {
            Some(Bson::String(name) | Bson::Symbol(name)) => {
                if name.is_empty() || name.starts_with('.') || name.contains('\0') {
                    return Err(Error::new(
                        73,
                        "InvalidNamespace",
                        "invalid collection name",
                    ));
                }
                Target::Name(name.clone())
            }
            Some(Bson::Binary(value)) if value.subtype == BinarySubtype::Uuid => {
                let bytes = value.bytes.as_slice().try_into().map_err(|_| {
                    Error::new(207, "InvalidUUID", "collection UUID must contain 16 bytes")
                })?;
                Target::Uuid(Uuid::from_bytes(bytes))
            }
            _ => return Err(type_error("listIndexes", "string or UUID")),
        };
        crate::session::validate(command)?;
        if command.contains_key("help") {
            return Err(Error::unsupported("listIndexes help is not implemented"));
        }
        // A zero time limit disables the deadline. Positive deadlines need a
        // shared interruptible command context before they can be accepted.
        if let Some(value) = command.get("maxTimeMS") {
            let count = crate::key::numeric_i64(value)
                .ok()
                .flatten()
                .filter(|count| *count >= 0)
                .ok_or_else(|| Error::bad_value("maxTimeMS must be a nonnegative integer"))?;
            if crate::compare::compare(value, &Bson::Int64(count))? != Ordering::Equal {
                return Err(Error::bad_value("maxTimeMS must be an integer"));
            }
            if count != 0 {
                return Err(Error::unsupported("command deadlines are not implemented"));
            }
        }
        local_read_concern(command, "listIndexes")?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "listIndexes does not support writeConcern",
            ));
        }
        if build_uuid && build_info {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "index build flags cannot both be true",
            ));
        }
        Ok(Self {
            target,
            batch_size,
            build_info,
        })
    }
}

fn optional_bool(
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
    value: &Bson,
) -> Result<Option<bool>> {
    Ok(match value {
        Bson::Null | Bson::Undefined => None,
        Bson::Boolean(flag) => Some(*flag),
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            Some(crate::compare::compare(value, &Bson::Int32(0))? != Ordering::Equal)
        }
        _ => return Err(type_error(field, "boolean or number")),
    })
}

pub(crate) fn validate_read_concern_type(command: &Document) -> Result<()> {
    if command
        .get("readConcern")
        .is_some_and(|value| !matches!(value, Bson::Null | Bson::Undefined | Bson::Document(_)))
    {
        return Err(type_error("readConcern", "object"));
    }
    Ok(())
}

pub(crate) fn local_read_concern(command: &Document, name: &str) -> Result<()> {
    if crate::read_metadata::write_time_bound(command, name).is_some() {
        return Ok(());
    }
    let Ok(concern) = command.get_document("readConcern") else {
        return Ok(());
    };
    for (field, value) in concern {
        match field.as_str() {
            Some("level") => match value {
                Bson::Null | Bson::Undefined => (),
                Bson::String(level) if level == "local" => (),
                Bson::String(level)
                    if matches!(
                        level.as_str(),
                        "majority" | "available" | "linearizable" | "snapshot"
                    ) =>
                {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        format!("{name} requires local readConcern"),
                    ));
                }
                Bson::String(_) => return Err(Error::bad_value("unknown readConcern level")),
                _ => return Err(type_error("readConcern.level", "string")),
            },
            Some("afterClusterTime") | Some("atClusterTime") | Some("afterOpTime") => {
                return Err(Error::unsupported("causal readConcern is not implemented"));
            }
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    "unknown readConcern field",
                ))
            }
        }
    }
    Ok(())
}

fn type_error(field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized), kind: &str) -> Error {
    Error::new(14, "TypeMismatch", format!("{field} must be a {kind}"))
}
