//! Local database discovery over catalog metadata and native disk measurements.
use crate::{
    command,
    ddl_request::{field, wrong_type},
    error::{Error, Result},
    query::Query,
};
use bson::{doc, Bson, Document};
use std::time::{Duration, Instant};

#[path = "database_listing_envelope.rs"]
mod envelope;

pub(crate) struct Request {
    pub name_only: bool,
    pub filter: Query,
    pub help: bool,
    deadline: Option<Instant>,
}

impl Request {
    pub fn parse(command: &Document, context: &crate::expression::Context) -> Result<Self> {
        if let Some(value) = command.get("$readPreference") {
            envelope::read_preference(value)?;
        }
        if let Some(value) = command.get("readConcern") {
            if !matches!(value, Bson::Null | Bson::Undefined | Bson::Document(_)) {
                return Err(wrong_type("request.readConcern", value, "object"));
            }
        }
        let mut database_envelope = Document::new();
        if let Some(value) = command.get("$db") {
            database_envelope.insert("$db", value.clone());
        }
        command::validate_generic_fields(&database_envelope)?;
        let mut name_only = false;
        let mut predicate = None;
        for (key, value) in command {
            field(
                "listDatabases",
                key,
                &[
                    "listDatabases",
                    "nameOnly",
                    "authorizedDatabases",
                    "filter",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "help",
                ],
            )?;
            match key.as_str() {
                "nameOnly" => {
                    name_only = crate::write_concern::safe_bool(
                        "listDatabases.nameOnly",
                        value,
                        "bool, int, decimal, double, long",
                    )?
                    .unwrap_or(false)
                }
                "authorizedDatabases" => {
                    if !matches!(value, Bson::Null | Bson::Undefined | Bson::Boolean(_)) {
                        return Err(wrong_type(
                            "listDatabases.authorizedDatabases",
                            value,
                            "bool",
                        ));
                    }
                }
                "filter" => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::Document(value) => predicate = Some(value),
                    value => return Err(wrong_type("listDatabases.filter", value, "object")),
                },
                _ => (),
            }
        }
        let help = crate::distinct::help_requested(command)?;
        if help {
            return Ok(Self {
                name_only,
                filter: Query::parse(&Document::new())?,
                help,
                deadline: None,
            });
        }
        if command.get_str("$db") != Ok("admin") {
            return Err(Error::new(
                13,
                "Unauthorized",
                "listDatabases may only be run against the admin database.",
            ));
        }
        let deadline = if let Some(value) = command.get("maxTimeMS") {
            let count = crate::key::numeric_i64(value)?
                .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
            if !(0..=i64::from(i32::MAX)).contains(&count) {
                return Err(Error::bad_value(format!(
                    "{count} value for maxTimeMS is out of range [0, 2147483647]"
                )));
            }
            if matches!(value, Bson::Double(_))
                && crate::key::numeric_integer(value)? != Some(count)
            {
                return Err(Error::bad_value("maxTimeMS has non-integral value"));
            }
            (count != 0).then(|| Instant::now() + Duration::from_millis(count as u64))
        } else {
            None
        };
        envelope::read_concern(command)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        let empty = Document::new();
        let filter = Query::parse_catalog(predicate.unwrap_or(&empty), context)?;
        Ok(Self {
            name_only,
            filter,
            help,
            deadline,
        })
    }

    pub fn check_deadline(&self) -> Result<()> {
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
}

pub(crate) fn help() -> Document {
    doc! {"help": "help for: listDatabases { listDatabases:1, [filter: <filterObject>] [, nameOnly: true ] }\nlist databases on this server", "ok": 1.0}
}
