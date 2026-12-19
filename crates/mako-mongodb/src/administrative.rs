//! Shared envelope for administrative commands outside Stable API v1.
//! Command-specific field parsing runs before help and authorization.
use crate::{
    error::{Error, Result},
    read_metadata,
    request_fields::Fields,
    request_metadata,
};
use bson::Document;
use std::time::Instant;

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
        let fields = match raw {
            Some(bytes) => Fields::raw(
                bson::RawDocument::from_bytes(bytes)
                    .map_err(|error| Error::bad_value(error.to_string()))?,
            )?,
            None => Fields::borrowed(command),
        };
        let metadata = request_metadata::parse(&fields)?;
        request_metadata::api(&metadata.command)?;
        if metadata.command.get_bool("apiStrict") == Ok(true) {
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

    pub fn help_requested(&self) -> Result<bool> {
        self.metadata.session.validate(self.name)?;
        request_metadata::validate_database(&self.metadata.database)?;
        crate::distinct::help_requested(&self.metadata.command)
    }

    pub fn options(&self, admin_only: bool) -> Result<Option<Instant>> {
        self.check_options(admin_only, false)
    }

    pub fn check_options(
        &self,
        admin_only: bool,
        accepts_write_concern: bool,
    ) -> Result<Option<Instant>> {
        if admin_only && self.metadata.database != b"admin" {
            return Err(Error::new(
                13,
                "Unauthorized",
                format!("{} may only be run against the admin database.", self.name),
            ));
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
