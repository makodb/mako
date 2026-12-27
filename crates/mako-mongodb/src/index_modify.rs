//! collMod parses index and view fields in their original command order.
use crate::{
    ddl_request,
    error::{Error, Result},
};
use bson::{Bson, Document};

pub(crate) const HELP: &str = "Sets collection options.\nExample: { collMod: 'foo', viewOn: 'bar'} Example: { collMod: 'foo', index: {keyPattern: {a: 1}, expireAfterSeconds: 600} Example: { collMod: 'foo', index: {name: 'bar', expireAfterSeconds: 600} }\n";

#[derive(Default)]
pub(crate) struct Change {
    pub name: Option<String>,
    pub key: Option<Document>,
    pub hidden: Option<bool>,
    pub expiration: Option<i32>,
    pub unique: Option<bool>,
    pub prepared: Option<bool>,
    pub non_unique: Option<bool>,
}

fn flag(path: &str, value: &Bson, strict: bool) -> Result<Option<bool>> {
    let parsed = crate::write_concern::safe_bool(path, value, "double, decimal, bool, long, int")?;
    if strict && parsed.is_some() {
        return Err(Error::new(
            323,
            "APIStrictError",
            format!("BSON field '{path}' is not allowed with apiStrict:true."),
        ));
    }
    Ok(parsed)
}

impl Change {
    fn parse(document: &Document, strict: bool) -> Result<Self> {
        let mut change = Self::default();
        for (field, value) in document {
            let path = format!("collMod.index.{field}");
            match field.as_str() {
                Some(
                    "name" | "keyPattern" | "hidden" | "expireAfterSeconds" | "unique"
                    | "prepareUnique" | "forceNonUnique",
                ) if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("name") => {
                    change.name = Some(
                        value
                            .as_str()
                            .ok_or_else(|| ddl_request::wrong_type(&path, value, "string"))?
                            .into(),
                    );
                }
                Some("keyPattern") => {
                    change.key = Some(
                        value
                            .as_document()
                            .ok_or_else(|| ddl_request::wrong_type(&path, value, "object"))?
                            .clone(),
                    );
                }
                Some("hidden") => change.hidden = flag(&path, value, false)?,
                Some("unique") => change.unique = flag(&path, value, strict)?,
                Some("prepareUnique") => change.prepared = flag(&path, value, strict)?,
                Some("forceNonUnique") => change.non_unique = flag(&path, value, strict)?,
                Some("expireAfterSeconds") => {
                    change.expiration = Some(crate::key::numeric_i32(value)?.ok_or_else(|| {
                        ddl_request::wrong_types(&path, value, "int, decimal, double, long")
                    })?);
                }
                _ => return Err(ddl_request::unknown("collMod.index", field)),
            }
        }
        Ok(change)
    }

    pub fn modifications(&self) -> usize {
        [
            self.hidden.is_some(),
            self.expiration.is_some(),
            self.unique.is_some(),
            self.prepared.is_some(),
            self.non_unique.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count()
    }
}

pub(crate) struct Request {
    pub view: crate::view::Options,
    pub series: Option<crate::timeseries::WindowOptions>,
    pub index: Option<Change>,
    pub dry_run: bool,
    pub strict: bool,
    pub validation: crate::collection_validation_options::Options,
}

impl Request {
    pub fn parse(command: &Document) -> Result<Self> {
        let strict = command.get_bool("apiStrict").unwrap_or(false);
        let mut request = Self {
            view: crate::view::Options::default(),
            series: None,
            index: None,
            dry_run: false,
            strict,
            validation: crate::collection_validation_options::Options::default(),
        };
        for (field, value) in command {
            ddl_request::field(
                "collMod",
                field,
                &[
                    "collMod",
                    "timeseries",
                    "cappedSize",
                    "cappedMax",
                    "expireAfterSeconds",
                    "validator",
                    "validationLevel",
                    "validationAction",
                    crate::collection_validation_options::IMAGES,
                    "viewOn",
                    "pipeline",
                    "index",
                    "help",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "dryRun",
                ],
            )?;
            if field == "timeseries" {
                if !matches!(value, Bson::Null | Bson::Undefined) {
                    request.series = Some(crate::timeseries::WindowOptions::parse_change(
                        value, strict,
                    )?);
                }
            } else if field == "index" {
                if !matches!(value, Bson::Null | Bson::Undefined) {
                    request.index = Some(Change::parse(
                        value.as_document().ok_or_else(|| {
                            ddl_request::wrong_type("collMod.index", value, "object")
                        })?,
                        strict,
                    )?);
                }
            } else if field == "dryRun" {
                request.dry_run = flag("collMod.dryRun", value, strict)?.unwrap_or(false);
            } else {
                if !request.validation.field(field, value, "collMod")? {
                    request.view.field(field, value, "collMod")?;
                }
            }
        }
        crate::command::validate_generic_fields(command)?;
        Ok(request)
    }

    pub fn unique_conversion(&self) -> bool {
        !self.dry_run
            && self
                .index
                .as_ref()
                .is_some_and(|change| change.unique == Some(true))
    }

    pub fn validate_mode(&self) -> Result<()> {
        if self.series.is_some()
            && (self.index.is_some()
                || self.validation.changed()
                || self.view.source.is_some()
                || self.view.pipeline.is_some())
        {
            return Err(invalid("Cannot combine timeseries option with other modification options in a single collMod command. Send separate collMod commands for timeseries and other options."));
        }
        if self.dry_run {
            let index = self
                .index
                .as_ref()
                .ok_or_else(|| invalid("dry run mode requires an valid index modification."))?;
            if index.unique != Some(true) {
                return Err(invalid(
                    "dry run mode requires an index modification with unique: true.",
                ));
            }
        }
        Ok(())
    }

    pub fn collection_options(&self) -> Result<()> {
        if self.series.is_some() {
            return Err(invalid(
                "option only supported on a time-series collection: timeseries",
            ));
        }
        let field = if self.view.source.is_some() {
            Some("viewOn")
        } else if self.view.pipeline.is_some() {
            Some("pipeline")
        } else {
            None
        };
        if let Some(field) = field {
            return Err(invalid(format!("option only supported on a view: {field}")));
        }
        Ok(())
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}
