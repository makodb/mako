//! Clustered collection options and their normalized catalog form.
//! A clustered key belongs to the collection, unlike a secondary index.
use crate::{
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    index_modify::invalid,
};
use bson::{doc, Bson, Document, FieldName};
pub(crate) mod record_id;
pub(crate) mod scan;

#[derive(Clone, Default)]
pub(crate) struct Options {
    pub index: Option<Document>,
    disabled: bool,
    expiration: Option<Bson>,
}

/// A router validates typed fields before assigning a database. The
/// selected shard checks the actual key and index options afterwards.
pub(crate) enum Index<'a> {
    Legacy(bool),
    Spec {
        key: &'a Document,
        unique: bool,
        name: &'a str,
        version: i32,
    },
}

impl<'a> Index<'a> {
    pub(crate) fn parse(value: &'a Bson) -> Result<Self> {
        let input = match value {
            Bson::Document(spec) => spec,
            Bson::Null | Bson::Undefined => {
                return Err(wrong_types("create.clusteredIndex", value, ""))
            }
            other => {
                return Ok(Self::Legacy(
                    crate::write_concern::safe_bool("create.clusteredIndex", other, "")?
                        == Some(true),
                ))
            }
        };
        const FIELD: &str = "create.clusteredIndex";
        let mut key = None;
        let mut unique = None;
        let mut name = "_id_";
        let mut version = 2;
        for (field, value) in input {
            if !matches!(field.as_str(), Some("key" | "unique" | "name" | "v")) {
                return Err(unknown(FIELD, field));
            }
            if matches!(value, Bson::Null | Bson::Undefined) {
                continue;
            }
            let path = format!("{FIELD}.{field}");
            match field.as_str() {
                Some("key") => {
                    key = Some(
                        value
                            .as_document()
                            .ok_or_else(|| wrong_type(&path, value, "object"))?,
                    );
                }
                Some("unique") => {
                    unique = crate::write_concern::safe_bool(
                        &path,
                        value,
                        "decimal, bool, int, long, double",
                    )?;
                }
                Some("name") => {
                    name = value
                        .as_str()
                        .ok_or_else(|| wrong_type(&path, value, "string"))?;
                }
                Some("v") => {
                    version = crate::key::numeric_i64(value)?
                        .ok_or_else(|| wrong_types(&path, value, "int, decimal, long, double"))?
                        .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                        as i32;
                }
                _ => unreachable!(),
            }
        }
        let key = key.ok_or_else(|| missing("create.clusteredIndex.key"))?;
        let unique = unique.ok_or_else(|| missing("create.clusteredIndex.unique"))?;
        Ok(Self::Spec {
            key,
            unique,
            name,
            version,
        })
    }

    pub(crate) fn apply(self, options: &mut Options, view: bool) -> Result<()> {
        if view && !matches!(self, Self::Legacy(false)) {
            return Err(view_error());
        }
        let (key, unique, name, version) = match self {
            Self::Legacy(false) => { options.disabled = true; return Ok(()); }
            Self::Legacy(true) => return Err(Error::new(5979703,"Location5979703",
                "The 'clusteredIndex' legacy format {clusteredIndex: <bool>} is only supported for specific internal collections and vice versa")),
            Self::Spec {key,unique,name,version} => (key,unique,name,version),
        };
        if !unique {
            return Err(Error::new(
                5979700,
                "Location5979700",
                "The clusteredIndex option requires unique: true to be specified",
            ));
        }
        if key.len() != 1
            || !key.contains_key("_id")
            || crate::compare::compare(&key["_id"], &Bson::Int32(1))? != std::cmp::Ordering::Equal
        {
            return Err(Error::new(
                197,
                "InvalidIndexSpecificationOption",
                "The clusteredIndex option is only supported for key: {_id: 1}",
            ));
        }
        let spec = doc! {"v":version, "key":key, "name":name, "unique":true};
        if version != 2 {
            let mut message = b"Invalid clusteredIndex specification ".to_vec();
            crate::bson_diagnostic::document(&mut message, &spec)?;
            message.extend_from_slice(
                format!("; cannot create a clusteredIndex with v={version}").as_bytes(),
            );
            return Err(Error::from_bytes(5979704, "Location5979704", message));
        }
        if name.is_empty() || name.contains('\0') {
            return Err(Error::new(
                67,
                "CannotCreateIndex",
                if name.is_empty() {
                    "The clusteredIndex name cannot be empty"
                } else {
                    "The clusteredIndex name cannot contain NUL bytes"
                },
            ));
        }
        options.index = Some(spec);
        Ok(())
    }
}

pub(crate) fn validate_capped(capped: &crate::capped::Options) -> Result<()> {
    if capped.size.is_some() {
        return Err(Error::new(6049200,"Location6049200",
                "'size' field for capped collections is not allowed on clustered collections. Did you mean 'capped: true' with 'expireAfterSeconds'?"));
    }
    if capped.max.is_some() {
        return Err(Error::new(6049204,"Location6049204",
                "'max' field for capped collections is not allowed on clustered collections. Did you mean 'capped: true' with 'expireAfterSeconds'?"));
    }
    if capped.enabled == Some(true) {
        return Err(Error::new(
            6127800,
            "Location6127800",
            "Clustered capped collection only available with 'enableTestCommands' server parameter",
        ));
    }
    Ok(())
}

fn view_error() -> Error {
    Error::new(
        6026500,
        "Location6026500",
        "The 'clusteredIndex' option is not supported with views",
    )
}

impl Options {
    pub(crate) fn field(&mut self, field: &FieldName, value: &Bson, command: &str) -> Result<bool> {
        match (command, field.as_str()) {
            ("create", Some("clusteredIndex")) => Index::parse(value)?.apply(self, false)?,
            ("create" | "collMod", Some("expireAfterSeconds")) => {
                let path = format!("{command}.expireAfterSeconds");
                self.expiration = match value {
                    Bson::Null | Bson::Undefined if command == "create" => None,
                    Bson::String(_) if command == "collMod" => Some(value.clone()),
                    _ => {
                        let expected = if command == "create" {
                            "double, long, int, decimal"
                        } else {
                            ""
                        };
                        Some(Bson::Int64(
                            crate::key::numeric_i64(value)?
                                .ok_or_else(|| wrong_types(&path, value, expected))?,
                        ))
                    }
                };
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn expiration_requested(&self) -> bool {
        self.expiration.is_some()
    }

    pub(crate) fn validate_create(
        &self,
        capped: &crate::capped::Options,
        view: bool,
        id_index: bool,
    ) -> Result<()> {
        if self.index.is_none() {
            if self.expiration.is_some() {
                return Err(invalid(if self.disabled {
                    "'expireAfterSeconds' can be used only for clustered collections or timeseries collections"
                } else {
                    "'expireAfterSeconds' is only supported on time-series collections or when the 'clusteredIndex' option is specified"
                }));
            }
            return Ok(());
        }
        if view {
            return Err(view_error());
        }
        if capped.auto_index == Some(false) {
            return Err(Error::new(
                6026501,
                "Location6026501",
                "The 'clusteredIndex' option does not support {autoIndexId: false}",
            ));
        }
        if id_index {
            return Err(invalid(
                "The 'clusteredIndex' option is not supported with the 'idIndex' option",
            ));
        }
        validate_capped(capped)?;
        self.validate_expiration(true)
    }

    pub(crate) fn validate_expiration(&self, clustered: bool) -> Result<()> {
        let Some(expiration) = &self.expiration else {
            return Ok(());
        };
        if !clustered {
            return Err(invalid(
                "'expireAfterSeconds' option is only supported on collections clustered by _id",
            ));
        }
        match expiration {
            Bson::String(value) if value != "off" => Err(invalid(format!(
                "Invalid string value for the 'clusteredIndex::expireAfterSeconds' option. Got: '{value}'. Accepted value is 'off'"))),
            Bson::Int64(value) => validate_lifetime(*value),
            _ => Ok(()),
        }
    }

    pub(crate) fn write(&self, options: &mut Document) {
        if let Some(spec) = &self.index {
            options.insert("clusteredIndex", spec);
        }
        match &self.expiration {
            Some(Bson::String(_)) => {
                options.remove("expireAfterSeconds");
            }
            Some(value) => {
                options.insert("expireAfterSeconds", value);
            }
            None => (),
        }
    }
}

pub(crate) fn validate_lifetime(seconds: i64) -> Result<()> {
    if seconds < 0 {
        return Err(invalid(
            "TTL index 'expireAfterSeconds' option cannot be less than 0",
        ));
    }
    let now = bson::DateTime::now().timestamp_millis() / 1000;
    if seconds > now {
        return Err(invalid(format!("TTL index 'expireAfterSeconds' option cannot exceed time since last epoch ({now}s) for time-series collections, found {seconds}")));
    }
    Ok(())
}
