//! Collection statistics request parsing, including IDL validation order.
use crate::{
    command::bson_type_name,
    ddl_request::{field, wrong_type, wrong_types},
    error::{Error, Result},
    read_metadata,
};
use bson::{doc, Bson, Document};
use std::time::Instant;

#[path = "collection_stats_stage.rs"]
mod stage;
pub(crate) use stage::Stage;

#[derive(Clone, Copy)]
pub(crate) enum Detail {
    Namespace,
    Query,
    Command,
    Storage,
    Count,
}

pub(crate) struct Request {
    pub database: String,
    pub collection: String,
    pub scale: i32,
    pub wait_for_lock: bool,
    pub help: bool,
    pub detail: Detail,
    pub query_exec: bool,
    deadline: Option<Instant>,
}

impl Request {
    pub fn parse(command: &Document) -> Result<Self> {
        if let Some(value) = command.get("readConcern") {
            if !matches!(value, Bson::Null | Bson::Undefined | Bson::Document(_)) {
                return Err(wrong_type("request.readConcern", value, "object"));
            }
        }
        if command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command collStats is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
        }
        read_metadata::generic(command)?;
        let database = command.get_str("$db").expect("validated database");
        if database.len() > 63 {
            return Err(namespace_error(format!(
                "db name must be at most 63 characters, found: {}",
                database.len()
            )));
        }
        if database.contains('.') {
            return Err(namespace_error(format!(
                "'.' is an invalid character in a db name: {database}"
            )));
        }
        let mut scale = 1;
        let mut wait_for_lock = true;
        for (key, value) in command {
            field(
                "collStats",
                key,
                &[
                    "collStats",
                    "collstats",
                    "scale",
                    "verbose",
                    "numericOnly",
                    "waitForLock",
                    "validationLevel",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "help",
                ],
            )?;
            match key.as_str() {
                Some("scale") if crate::router::active() && !matches!(value, Bson::Null | Bson::Undefined) => {
                    let n = crate::key::numeric_i64(value)?.ok_or_else(|| {
                        Error::new(4390201, "Location4390201", "scale has to be a number >= 1")
                    })?;
                    if n < 1 {
                        return Err(Error::new(4390200, "Location4390200", "scale has to be >= 1"));
                    }
                    scale = n.min(i64::from(i32::MAX)) as i32;
                }
                Some("scale") if !matches!(value, Bson::Null | Bson::Undefined) => {
                    scale = parse_scale(value, "collStats.scale", "int, decimal, long, double")?;
                }
                Some("verbose" | "numericOnly" | "waitForLock") => {
                    let flag = parse_flag(key, value)?;
                    if key == "waitForLock" { wait_for_lock = flag; }
                }
                Some("validationLevel") => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::String(level) if matches!(level.as_str(), "off" | "moderate" | "strict") => (),
                    Bson::String(level) => return Err(Error::bad_value(format!("Enumeration value '{level}' for field 'collStats.validationLevel' is not a valid value."))),
                    value => return Err(wrong_type("collStats.validationLevel", value, "string")),
                },
                _ => (),
            }
        }
        let value = command.values().next().expect("dispatched command");
        let collection = match value {
            Bson::String(name) | Bson::Symbol(name) => name,
            value => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!("collection name has invalid type {}", bson_type_name(value)),
                ))
            }
        };
        validate_namespace(database, collection)?;
        crate::session::validate(command)?;
        let help = crate::distinct::help_requested(command)?;
        let deadline = if help {
            None
        } else {
            let deadline = read_metadata::deadline(command)?;
            read_metadata::read_concern(command, "collStats")?;
            if command.contains_key("writeConcern") {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    "Command does not support writeConcern",
                ));
            }
            deadline
        };
        Ok(Self {
            database: database.to_owned(),
            collection: collection.clone(),
            scale,
            wait_for_lock,
            help,
            detail: Detail::Command,
            query_exec: false,
            deadline,
        })
    }

    pub fn namespace(&self) -> String {
        format!("{}.{}", self.database, self.collection)
    }

    pub fn check_deadline(&self) -> Result<()> {
        read_metadata::check_deadline(self.deadline)
    }
}

pub(crate) fn parse_flag(key: &bson::FieldName, value: &Bson) -> Result<bool> {
    value.as_bool().ok_or_else(|| {
        Error::new(
            14,
            "TypeMismatch",
            format!(
                "Field '{key}' should be a boolean value, but found: {}",
                bson_type_name(value)
            ),
        )
    })
}

fn parse_scale(value: &Bson, path: &str, types: &str) -> Result<i32> {
    let number = crate::key::numeric_i64(value)?.ok_or_else(|| wrong_types(path, value, types))?;
    let scale = number.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    if scale < 1 {
        return Err(Error::bad_value(format!(
            "BSON field 'scale' value must be >= 1, actual value '{scale}'"
        )));
    }
    Ok(scale)
}

pub(crate) fn validate_namespace(database: &str, collection: &str) -> Result<()> {
    if collection.contains('\0') {
        return Err(namespace_error(
            "namespaces cannot have embedded null characters",
        ));
    }
    if collection.starts_with('.') {
        return Err(namespace_error(format!(
            "Collection names cannot start with '.': {collection}"
        )));
    }
    if collection.is_empty()
        || database.is_empty()
        || database.chars().any(|c| " /\\\"\0".contains(c))
    {
        let name = if collection.is_empty() {
            database.to_owned()
        } else {
            format!("{database}.{collection}")
        };
        return Err(namespace_error(format!(
            "Invalid namespace specified: {name}"
        )));
    }
    Ok(())
}

fn namespace_error(message: impl Into<String>) -> Error {
    Error::new(73, "InvalidNamespace", message)
}

pub(crate) fn help() -> Document {
    doc! {"help": "help for: collStats { collStats:\"blog.posts\" , scale : 1 } scale divides sizes e.g. for KB use 1024.\navgObjSize - in bytes", "ok": 1.0}
}
