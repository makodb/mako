//! collMod parses index and view fields in their original command order.
use crate::{
    ddl_request,
    error::{Error, Result},
};
use bson::{Bson, Document};

#[derive(Default)]
pub(crate) struct Change {
    pub name: Option<String>,
    pub key: Option<Document>,
    pub hidden: Option<bool>,
    pub expiration: Option<i32>,
}

impl Change {
    fn parse(document: &Document) -> Result<Self> {
        let mut change = Self::default();
        for (field, value) in document {
            let path = format!("collMod.index.{field}");
            match field.as_str() {
                Some("name" | "keyPattern" | "hidden" | "expireAfterSeconds")
                    if matches!(value, Bson::Null | Bson::Undefined) => {}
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
                Some("hidden") => {
                    change.hidden = crate::write_concern::safe_bool(
                        &path,
                        value,
                        "double, decimal, bool, long, int",
                    )?;
                }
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
}

pub(crate) struct Request {
    pub view: crate::view::Options,
    pub index: Option<Change>,
}

impl Request {
    pub fn parse(command: &Document) -> Result<Self> {
        let mut request = Self {
            view: crate::view::Options::default(),
            index: None,
        };
        for (field, value) in command {
            ddl_request::field(
                "collMod",
                field,
                &[
                    "collMod",
                    "viewOn",
                    "pipeline",
                    "index",
                    "writeConcern",
                    "maxTimeMS",
                ],
            )?;
            if field == "index" {
                if !matches!(value, Bson::Null | Bson::Undefined) {
                    request.index = Some(Change::parse(value.as_document().ok_or_else(|| {
                        ddl_request::wrong_type("collMod.index", value, "object")
                    })?)?);
                }
            } else {
                request.view.field(field, value, "collMod")?;
            }
        }
        crate::command::validate_generic_fields(command)?;
        Ok(request)
    }

    pub fn collection_options(&self) -> Result<()> {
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
