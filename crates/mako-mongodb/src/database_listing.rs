//! Local database discovery over catalog metadata and native disk measurements.
use crate::{
    ddl_request::{field, wrong_type},
    error::{Error, Result},
    query::Query,
    read_metadata as envelope,
};
use bson::{doc, Bson, Document};
use std::time::Instant;

pub(crate) struct Request {
    pub name_only: bool,
    pub filter: Query,
    pub help: bool,
    deadline: Option<Instant>,
}

impl Request {
    pub fn parse(command: &Document, context: &crate::expression::Context) -> Result<Self> {
        envelope::generic(command)?;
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
                Some("nameOnly") => {
                    name_only = crate::write_concern::safe_bool(
                        "listDatabases.nameOnly",
                        value,
                        "bool, int, decimal, double, long",
                    )?
                    .unwrap_or(false)
                }
                Some("authorizedDatabases") => {
                    if !matches!(value, Bson::Null | Bson::Undefined | Bson::Boolean(_)) {
                        return Err(wrong_type(
                            "listDatabases.authorizedDatabases",
                            value,
                            "bool",
                        ));
                    }
                }
                Some("filter") => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::Document(value) => predicate = Some(value),
                    value => return Err(wrong_type("listDatabases.filter", value, "object")),
                },
                _ => (),
            }
        }
        crate::session::validate(command)?;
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
        let deadline = envelope::deadline(command)?;
        envelope::read_concern(command, "listDatabases")?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        // Expressions inside a catalog filter reach the same interrupt points
        // as ordinary reads, so their work must share the command deadline.
        crate::operation::set_deadline(deadline);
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
        envelope::check_deadline(self.deadline)
    }
}

pub(crate) fn help() -> Document {
    doc! {"help": "help for: listDatabases { listDatabases:1, [filter: <filterObject>] [, nameOnly: true ] }\nlist databases on this server", "ok": 1.0}
}
