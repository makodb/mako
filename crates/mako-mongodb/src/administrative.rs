//! Shared envelope for administrative commands.
//! Command-specific field parsing runs before help and authorization.
use crate::{
    ddl_request::missing,
    error::{Error, Result},
    read_metadata,
    request_fields::Fields,
    request_metadata,
};
use bson::{spec::BinarySubtype, Bson, Document};
use std::time::Instant;

enum Api {
    OutsideV1,
    Stable,
    Internal,
}

pub(crate) struct Request<'a> {
    pub fields: Fields<'a>,
    pub metadata: request_metadata::Request,
    name: &'a str,
}

impl<'a> Request<'a> {
    pub fn parse(
        command: &'a Document,
        raw: Option<&'a [u8]>,
        name: &'a str,
        unsupported_sequence: bool,
    ) -> Result<Self> {
        Self::parse_with(
            command,
            raw,
            name,
            unsupported_sequence,
            false,
            Api::OutsideV1,
        )
    }

    pub fn stable(command: &'a Document, raw: Option<&'a [u8]>, name: &'a str) -> Result<Self> {
        Self::parse_with(command, raw, name, false, false, Api::Stable)
    }

    /// Internal shard commands still parse generic argument types, including
    /// API fields, but don't enforce a public API declaration.
    pub fn internal(command: &'a Document, raw: Option<&'a [u8]>, name: &'a str) -> Result<Self> {
        Self::parse_with(command, raw, name, false, false, Api::Internal)
    }

    pub fn legacy(
        command: &'a Document,
        raw: Option<&'a [u8]>,
        name: &'a str,
        sequences: bool,
    ) -> Result<Self> {
        Self::parse_with(command, raw, name, sequences, true, Api::OutsideV1)
    }

    fn parse_with(
        command: &'a Document,
        raw: Option<&'a [u8]>,
        name: &'a str,
        unsupported_sequence: bool,
        legacy: bool,
        api: Api,
    ) -> Result<Self> {
        let fields = match raw {
            Some(bytes) => Fields::raw(
                bson::RawDocument::from_bytes(bytes)
                    .map_err(|error| Error::bad_value(error.to_string()))?,
            )?,
            None => Fields::borrowed(command),
        };
        let metadata = if legacy {
            request_metadata::parse_legacy(&fields)?
        } else {
            request_metadata::parse(&fields)?
        };
        if !matches!(api, Api::Internal) {
            request_metadata::api(&metadata.command)?;
        }
        if matches!(api, Api::OutsideV1) && metadata.command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(323,"APIStrictError",format!("Provided apiStrict:true, but the command {name} is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.")));
        }
        if let Some(field) = fields
            .0
            .iter()
            .find(|field| field.name == "$readPreference")
        {
            read_metadata::read_preference_field(field)?;
        }
        if unsupported_sequence {
            return Err(Error::new(
                40472,
                "Location40472",
                format!("The {name} command does not support document sequences."),
            ));
        }
        Ok(Self {
            fields,
            metadata,
            name,
        })
    }

    pub fn collection(&self) -> Result<(&str, &str)> {
        let target = self.fields.0[0].value.as_ref();
        let collection = match target {
            Bson::String(name) | Bson::Symbol(name) => name,
            Bson::Binary(b) if b.subtype == BinarySubtype::Uuid => {
                return Err(Error::bad_value(
                    "Collection name must be provided. UUID is not valid in this context",
                ))
            }
            value => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "collection name has invalid type {}",
                        crate::command::bson_type_name(value)
                    ),
                ))
            }
        };
        let database = self
            .metadata
            .command
            .get_str("$db")
            .map_err(|_| missing("$db"))?;
        crate::collection_stats::validate_namespace(database, collection)?;
        Ok((database, collection))
    }

    pub fn help_requested(&self) -> Result<bool> {
        self.metadata.session.validate(self.name)?;
        request_metadata::validate_database(&self.metadata.database)?;
        crate::distinct::help_requested(&self.metadata.command)
    }

    pub fn options(&self, admin_only: bool) -> Result<Option<Instant>> {
        self.check_options(admin_only, false)
    }

    pub fn require_admin(&self) -> Result<()> {
        if self.metadata.database != b"admin" {
            return Err(Error::new(
                13,
                "Unauthorized",
                format!("{} may only be run against the admin database.", self.name),
            ));
        }
        Ok(())
    }

    pub fn check_options(
        &self,
        admin_only: bool,
        accepts_write_concern: bool,
    ) -> Result<Option<Instant>> {
        if admin_only {
            self.require_admin()?;
        }
        let command = &self.metadata.command;
        let deadline = read_metadata::deadline(command)?;
        if let Some(field) = request_metadata::optional_field(&self.fields, "readConcern") {
            read_metadata::read_concern_ordered(&field.document("readConcern")?, self.name)?;
        }
        if accepts_write_concern {
            crate::write_concern::parse(command)?;
        } else if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        read_metadata::check_deadline(deadline)?;
        Ok(deadline)
    }
}
