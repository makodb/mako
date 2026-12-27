//! dataSize parsing and range-bound construction, preserving validation phases.
use crate::{
    ddl_request::{field, missing, wrong_type, wrong_types},
    error::{Error, Result},
    index_bounds::{Bounds, Endpoint},
    read_metadata,
};
use bson::{doc, Bson, Document};
use std::time::Instant;

pub(crate) struct Request {
    pub database: String,
    pub collection: String,
    pub min: Document,
    pub max: Document,
    pub key_pattern: Document,
    pub estimate: bool,
    pub max_size: i64,
    pub max_objects: i64,
    pub help: bool,
    pub bounds_error: Option<&'static str>,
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
            return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command dataSize is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
        }
        read_metadata::generic(command)?;
        let envelope_database = command.get_str("$db").expect("validated database");
        database_shape(envelope_database)?;
        let (mut min, mut max, mut key_pattern) = (None, None, None);
        let (mut estimate, mut max_size, mut max_objects) = (false, 0, 0);
        for (key, value) in command {
            field(
                "dataSize",
                key,
                &[
                    "dataSize",
                    "datasize",
                    "min",
                    "max",
                    "keyPattern",
                    "estimate",
                    "maxSize",
                    "maxObjects",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "help",
                ],
            )?;
            match key.as_str() {
                Some("min") | Some("max") | Some("keyPattern")
                    if !matches!(value, Bson::Null | Bson::Undefined) =>
                {
                    let document = value
                        .as_document()
                        .ok_or_else(|| wrong_type(&format!("dataSize.{key}"), value, "object"))?;
                    match key.as_str() {
                        Some("min") => min = Some(document.clone()),
                        Some("max") => max = Some(document.clone()),
                        _ => key_pattern = Some(document.clone()),
                    }
                }
                Some("estimate") => {
                    estimate = crate::write_concern::safe_bool(
                        "dataSize.estimate",
                        value,
                        "int, double, bool, decimal, long",
                    )?
                    .unwrap_or(false)
                }
                Some("maxSize") | Some("maxObjects")
                    if !matches!(value, Bson::Null | Bson::Undefined) =>
                {
                    let number = crate::key::numeric_i64(value)?.ok_or_else(|| {
                        wrong_types(
                            &format!("dataSize.{key}"),
                            value,
                            "int, decimal, long, double",
                        )
                    })?;
                    if key == "maxSize" {
                        max_size = number;
                    } else {
                        max_objects = number;
                    }
                }
                _ => (),
            }
        }
        if invalid_database(envelope_database) {
            return Err(invalid_namespace(format!(
                "Invalid database name: '{envelope_database}'"
            )));
        }
        let namespace = match command.values().next().expect("dispatched command") {
            Bson::Null | Bson::Undefined => return Err(missing("dataSize.dataSize")),
            Bson::String(name) => name,
            value => return Err(wrong_type("dataSize.dataSize", value, "string")),
        };
        let (database, collection) = split_namespace(namespace)?;
        crate::session::validate(command)?;
        let help = crate::distinct::help_requested(command)?;
        let bounds_error = match (min.is_some(), max.is_some()) {
            (true, false) => Some("Max must be set if min is set."),
            (false, true) => Some("Max must not be set if min is not set."),
            _ => None,
        };
        let deadline = if help {
            None
        } else {
            let deadline = read_metadata::deadline(command)?;
            read_metadata::read_concern(command, "dataSize")?;
            if command.contains_key("writeConcern") {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    "Command does not support writeConcern",
                ));
            }
            if let Some(error) = bounds_error.filter(|_| !crate::router::active()) {
                return Err(Error::bad_value(error));
            }
            if database.is_empty() {
                return Err(Error::new(
                    28539,
                    "Location28539",
                    "need a valid database name",
                ));
            }
            if invalid_database(database) {
                return Err(Error::new(
                    13280,
                    "Location13280",
                    format!("invalid db name: {database}"),
                ));
            }
            if collection.is_empty() {
                return Err(invalid_namespace(format!(
                    "Namespace {database} is not a valid collection name"
                )));
            }
            deadline
        };
        Ok(Self {
            database: database.to_owned(),
            collection: collection.to_owned(),
            min: min.unwrap_or_default(),
            max: max.unwrap_or_default(),
            key_pattern: key_pattern.unwrap_or_default(),
            estimate,
            max_size,
            max_objects,
            help,
            bounds_error,
            deadline,
        })
    }

    pub fn check_deadline(&self) -> Result<()> {
        read_metadata::check_deadline(self.deadline)
    }

    pub(crate) fn check_shard_key(&self, key: &Document) -> Result<()> {
        if !self.key_pattern.is_empty()
            && !crate::compare::compare_documents(&self.key_pattern, key)?.is_eq()
        {
            return Err(Error::bad_value(
                "keyPattern must be empty or must be an object that equals the shard key",
            ));
        }
        if !self.min.is_empty() || !self.max.is_empty() {
            for (field, value) in [("min", &self.min), ("max", &self.max)] {
                if value.len() != key.len() || !key.keys().all(|k| value.contains_key(k)) {
                    return Err(Error::bad_value(format!(
                        "{field} value {} does not have shard key",
                        crate::router::collection::format_key(value)?
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn pattern(&self) -> Document {
        if self.key_pattern.is_empty() {
            self.min
                .keys()
                .map(|key| (key.clone(), Bson::Int32(1)))
                .collect()
        } else {
            self.key_pattern.clone()
        }
    }

    pub fn bounds(&self, pattern: &Document) -> Result<Bounds> {
        Ok(Bounds::range(
            Endpoint::new(bound(pattern, &self.min)?, true),
            Endpoint::new(bound(pattern, &self.max)?, false),
        ))
    }
}

fn invalid_namespace(message: impl Into<String>) -> Error {
    Error::new(73, "InvalidNamespace", message)
}
pub(crate) fn invalid_database(name: &str) -> bool {
    name.is_empty() || name.chars().any(|c| " /\\\"\0".contains(c))
}
fn database_shape(name: &str) -> Result<()> {
    if name.len() > 63 {
        return Err(invalid_namespace(format!(
            "db name must be at most 63 characters, found: {}",
            name.len()
        )));
    }
    if name.contains('.') {
        return Err(invalid_namespace(format!(
            "'.' is an invalid character in a db name: {name}"
        )));
    }
    Ok(())
}

pub(crate) fn split_namespace(namespace: &str) -> Result<(&str, &str)> {
    let (database, collection) = namespace.split_once('.').unwrap_or((namespace, ""));
    database_shape(database)?;
    if namespace.contains('\0') {
        return Err(invalid_namespace(
            "namespaces cannot have embedded null characters",
        ));
    }
    if collection.starts_with('.') {
        return Err(invalid_namespace(format!(
            "Collection names cannot start with '.': {collection}"
        )));
    }
    Ok((database, collection))
}

pub(crate) fn bound(pattern: &Document, input: &Document) -> Result<Vec<u8>> {
    extend(pattern, input, false)
}

pub(crate) fn extend(pattern: &Document, input: &Document, upper: bool) -> Result<Vec<u8>> {
    let mut fields = pattern.iter();
    for (name, _) in input {
        let Some((field, _)) = fields.next() else {
            let mut message = b"keyPattern ".to_vec();
            crate::bson_diagnostic::document(&mut message, pattern)?;
            message.extend_from_slice(b" shorter than bound ");
            crate::bson_diagnostic::document(&mut message, input)?;
            return Err(Error::from_bytes(
                349,
                "KeyPatternShorterThanBound",
                message,
            ));
        };
        if field != name {
            let mut message = b"field names of bound ".to_vec();
            crate::bson_diagnostic::document(&mut message, input)?;
            message.extend_from_slice(b" do not match those of keyPattern ");
            crate::bson_diagnostic::document(&mut message, pattern)?;
            return Err(Error::from_bytes(16634, "Location16634", message));
        }
    }
    let mut key = Vec::new();
    for (name, direction) in pattern {
        let descending =
            crate::compare::compare(direction, &Bson::Int32(0))? == std::cmp::Ordering::Less;
        let value = input.get(name).unwrap_or(if descending != upper {
            &Bson::MaxKey
        } else {
            &Bson::MinKey
        });
        let mut part = crate::ordered_key::encode(value)?;
        if descending {
            for byte in &mut part {
                *byte = !*byte;
            }
        }
        key.extend(part);
    }
    Ok(key)
}

pub(crate) fn help() -> Document {
    doc! {"help": "help for: dataSize Determine data size for a set of data in a certain range.\nExample: { dataSize:\"blog.posts\", keyPattern:{x:1}, min:{x:10}, max:{x:55} }\n{min} and {max} parameters are optional. They must either both be included or both omitted.\n{keyPattern} is an optional parameter indicating an index pattern that would be useful for iterating over the min/max bounds.\nIf keyPattern is omitted, it is inferred from the structure of min.\nNote: This command may take a while to run.", "ok": 1.0}
}
