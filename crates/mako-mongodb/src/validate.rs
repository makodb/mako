//! Standalone validate options, including BasicCommand boolean coercion.
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    operation_command::truthy,
    read_metadata,
};
use bson::{Bson, Document};
use std::time::Instant;

pub(crate) const HELP:&str = "Validate contents of a namespace by scanning its data structures for correctness.\nThis is a slow operation.\n\tAdd {full: true} option to do a more thorough check.\n\tAdd {background: true} to validate in the background.\n\tAdd {repair: true} to run repair mode.\n\tAdd {checkBSONConformance: true} to validate BSON documents more thoroughly.\n\tAdd {metadata: true} to only check collection metadata.\nCannot specify both {full: true, background: true}.";

pub(crate) struct Request<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub metadata: bool,
    pub conformance: bool,
    pub full: bool,
    pub repair: bool,
    pub deadline: Option<Instant>,
}

fn namespace(message: impl Into<String>) -> Error {
    Error::new(73, "InvalidNamespace", message)
}

fn conflict(first: &str, second: &str) -> Error {
    Error::new(72,"InvalidOptions",format!(
        "Running the validate command with both {{ {first}: true }} and {{ {second}: true }} is not supported."
    ))
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document, raw: Option<&[u8]>) -> Result<Option<Self>> {
        if command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(
                323,
                "APIStrictError",
                "Provided apiStrict:true, but the command validate is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.",
            ));
        }
        let database = command
            .get_str("$db")
            .map_err(|_| namespace("invalid database name"))?;
        crate::request_metadata::validate_database(database.as_bytes())?;
        let target = command.get("validate").unwrap_or(&Bson::Null);
        if let Some(name) = target.as_str().filter(|name| !name.is_empty()) {
            crate::collection_stats::validate_namespace(database, name)?;
        }
        if crate::distinct::help_requested(command)? {
            return Ok(None);
        }
        let deadline = read_metadata::deadline(command)?;
        read_metadata::local_concern(command, "validate", raw)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        let collection = match target {
            Bson::String(name) | Bson::Symbol(name) if !name.is_empty() => name,
            Bson::String(_) | Bson::Symbol(_) => {
                return Err(namespace(format!(
                    "Invalid namespace specified '{database}'"
                )))
            }
            Bson::Binary(binary) if binary.subtype == bson::spec::BinarySubtype::Uuid => {
                return Err(namespace(
                    "Collection name must be provided. UUID is not valid in this context",
                ))
            }
            value => {
                return Err(namespace(format!(
                    "collection name has invalid type {}",
                    bson_type_name(value)
                )))
            }
        };

        let flag = |name: &str| {
            command
                .get(name)
                .map(truthy)
                .transpose()
                .map(|b| b.unwrap_or(false))
        };
        let full = flag("full")?;
        let background = flag("background")?;
        let count = flag("enforceFastCount")?;
        let repair = flag("repair")?;
        let metadata = flag("metadata")?;
        let conformance = flag("checkBSONConformance")?;
        if background && full {
            return Err(conflict("background", "full"));
        }
        if background && count {
            return Err(conflict("background", "enforceFastCount"));
        }
        if background && repair {
            return Err(conflict("background", "repair"));
        }
        if count && repair {
            return Err(conflict("enforceFastCount", "repair"));
        }
        if conformance && repair {
            return Err(conflict("checkBSONConformance", "repair"));
        }
        if metadata && (full || count || background || repair || conformance) {
            return Err(Error::new(72,"InvalidOptions","Running the validate command with { metadata: true } is not supported with any other options"));
        }
        if full && command.contains_key("checkBSONConformance") && !conformance {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Cannot explicitly set 'checkBSONConformance: false' with full validation set.",
            ));
        }
        if background {
            return Err(Error::unsupported("Running the validate command with { background: true } is not supported in standalone mode"));
        }
        Ok(Some(Self {
            database,
            collection,
            metadata,
            conformance: conformance || full,
            full: full || count,
            repair,
            deadline,
        }))
    }
}
