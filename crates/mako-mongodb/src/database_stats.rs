//! Database statistics request parsing and BSON response types.
use crate::{
    ddl_request::{field, wrong_type, wrong_types},
    error::{Error, Result},
    read_metadata,
};
use bson::{doc, Bson, Document};
use std::time::Instant;

pub(crate) struct Request {
    pub database: String,
    pub scale: i64,
    pub free_storage: bool,
    pub help: bool,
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
            return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command dbStats is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
        }
        read_metadata::generic(command)?;
        let mut scale = 1;
        let mut free_storage = false;
        for (key, value) in command {
            field(
                "dbStats",
                key,
                &[
                    "dbStats",
                    "dbstats",
                    "scale",
                    "freeStorage",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "help",
                ],
            )?;
            match key.as_str() {
                Some("scale") => {
                    let value = match value {
                        Bson::Null | Bson::Undefined => continue,
                        Bson::Decimal128(_) => {
                            crate::arithmetic::round_number(value, 0, false, true)?
                        }
                        value => value.clone(),
                    };
                    scale = crate::key::numeric_i64(&value)?.ok_or_else(|| {
                        wrong_types("dbStats.scale", &value, "int, decimal, long, double")
                    })?;
                }
                Some("freeStorage") => {
                    free_storage = crate::write_concern::safe_bool(
                        "dbStats.freeStorage",
                        value,
                        "int, double, bool, decimal, long",
                    )?
                    .unwrap_or(false)
                }
                _ => (),
            }
        }
        let database = command
            .get_str("$db")
            .expect("validated database")
            .to_owned();
        crate::session::validate(command)?;
        let help = crate::distinct::help_requested(command)?;
        if help {
            return Ok(Self {
                database,
                scale,
                free_storage,
                help,
                deadline: None,
            });
        }
        let deadline = read_metadata::deadline(command)?;
        read_metadata::read_concern(command, "dbStats")?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        if scale <= 0 {
            return Err(Error::bad_value("Scale factor must be greater than zero"));
        }
        validate_database(&database)?;
        Ok(Self {
            database,
            scale,
            free_storage,
            help,
            deadline,
        })
    }

    pub fn check_deadline(&self) -> Result<()> {
        read_metadata::check_deadline(self.deadline)
    }
}

fn validate_database(name: &str) -> Result<()> {
    let message = if name.len() > 63 {
        Some(format!(
            "db name must be at most 63 characters, found: {}",
            name.len()
        ))
    } else if name.contains('.') {
        Some(format!("'.' is an invalid character in a db name: {name}"))
    } else if name.is_empty() || name.chars().any(|c| " /\\\"\0".contains(c)) {
        Some(format!("Invalid database name: '{name}'"))
    } else {
        None
    };
    match message {
        Some(message) => Err(Error::new(73, "InvalidNamespace", message)),
        None => Ok(()),
    }
}

pub(crate) fn help() -> Document {
    doc! {"help": "help for: dbStats Get stats on a database. Not instantaneous.\nSlower for databases with large .ns files.\nExample: { dbStats:1, scale:1 }", "ok": 1.0}
}
