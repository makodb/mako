//! Collection validation settings retain whether defaults were explicitly set.
use crate::{
    ddl_request,
    error::{Error, Result},
};
use bson::{Bson, Document};

pub(crate) const IMAGES: &str = "changeStreamPreAndPostImages";

#[derive(Clone, Default)]
pub(crate) struct Options {
    pub capped: crate::capped::Options,
    pub clustered: crate::clustered::Options,
    pub series: Option<crate::timeseries::Series>,
    pub storage: Document,
    pub identifier_version: Option<i32>,
    pub collation: Option<Document>,
    pub validator: Option<Document>,
    pub images: Option<bool>,
    pub level: Option<String>,
    pub action: Option<String>,
}

impl Options {
    pub fn field(&mut self, name: &bson::FieldName, value: &Bson, command: &str) -> Result<bool> {
        let field = match name.as_str() {
            Some("collation") if command == "create" => "collation",
            Some("validator") => "validator",
            Some(IMAGES) => IMAGES,
            Some("validationLevel") => "validationLevel",
            Some("validationAction") => "validationAction",
            _ if self.clustered.field(name, value, command)? => return Ok(true),
            _ => return self.capped.field(name, value, command, false),
        };
        if matches!(value, Bson::Null | Bson::Undefined) {
            return Ok(true);
        }
        let path = format!("{command}.{field}");
        if field == IMAGES {
            let object = value
                .as_document()
                .ok_or_else(|| ddl_request::wrong_type(&path, value, "object"))?;
            let enabled = format!("{path}.enabled");
            for (key, v) in object {
                if key != "enabled" {
                    return Err(ddl_request::unknown(&path, key));
                }
                self.images = Some(
                    v.as_bool()
                        .ok_or_else(|| ddl_request::wrong_type(&enabled, v, "bool"))?,
                );
            }
            if self.images.is_none() {
                return Err(ddl_request::missing(&enabled));
            }
        } else if field == "collation" {
            let spec = value
                .as_document()
                .ok_or_else(|| ddl_request::wrong_type(&path, value, "object"))?;
            self.collation = crate::collation::creation_spec(spec, &path)?;
        } else if field == "validator" {
            self.validator = Some(
                value
                    .as_document()
                    .ok_or_else(|| ddl_request::wrong_type(&path, value, "object"))?
                    .clone(),
            );
        } else {
            let text = value
                .as_str()
                .ok_or_else(|| ddl_request::wrong_type(&path, value, "string"))?;
            let accepted = if field == "validationLevel" {
                matches!(text, "off" | "strict" | "moderate")
            } else {
                matches!(text, "error" | "warn")
            };
            if !accepted {
                return Err(Error::bad_value(format!(
                    "Enumeration value '{text}' for field '{path}' is not a valid value."
                )));
            }
            if field == "validationLevel" {
                self.level = Some(text.into());
            } else {
                self.action = Some(text.into());
            }
        }
        Ok(true)
    }

    pub fn validate_images(&self, db: &str) -> Result<()> {
        if self.images == Some(true) && matches!(db, "admin" | "local" | "config") {
            return Err(crate::index_modify::invalid(format!(
                "{IMAGES} collection option is not supported on the {db} database"
            )));
        }
        Ok(())
    }

    pub fn first(&self) -> Option<&'static str> {
        if self.clustered.expiration_requested() {
            Some("expireAfterSeconds")
        } else if self.validator.is_some() {
            Some("validator")
        } else if self.level.is_some() {
            Some("validationLevel")
        } else if self.action.is_some() {
            Some("validationAction")
        } else if self.images.is_some() {
            Some(IMAGES)
        } else {
            self.capped.first()
        }
    }

    pub fn changed(&self) -> bool {
        self.first().is_some()
    }

    /// Creation omits unspecified defaults. Any non-null collMod validation
    /// field materializes both defaults, including an explicitly empty validator.
    pub fn information(&self, previous: Option<&Document>) -> Document {
        let mut values = previous.cloned().unwrap_or_default();
        values.extend(self.storage.clone());
        if let Some(series) = &self.series {
            values.insert("timeseries", series.options());
        }
        self.capped.write(&mut values);
        self.clustered.write(&mut values);
        if let Some(locale) = &self.collation {
            values.insert("collation", locale);
        }
        if let Some(enabled) = self.images {
            if enabled {
                values.insert(IMAGES, bson::doc! {"enabled":true});
            } else {
                values.remove(IMAGES);
            }
        }
        if let Some(validator) = &self.validator {
            if validator.is_empty() {
                values.remove("validator");
            } else {
                values.insert("validator", validator.clone());
            }
        }
        if let Some(level) = &self.level {
            values.insert("validationLevel", level.clone());
        }
        if let Some(action) = &self.action {
            values.insert("validationAction", action.clone());
        }
        if previous.is_some()
            && (self.validator.is_some() || self.level.is_some() || self.action.is_some())
        {
            if !values.contains_key("validationLevel") {
                values.insert("validationLevel", "strict");
            }
            if !values.contains_key("validationAction") {
                values.insert("validationAction", "error");
            }
        }
        let mut result = Document::new();
        for field in [
            "capped",
            "size",
            "max",
            "autoIndexId",
            "temp",
            "storageEngine",
            "indexOptionDefaults",
            "validator",
            "validationLevel",
            "validationAction",
            "collation",
            "clusteredIndex",
            "expireAfterSeconds",
            IMAGES,
            "timeseries",
        ] {
            if let Some(value) = values.remove(field) {
                result.insert(field, value);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_types_and_catalog_defaults_match_reference() {
        for line in include_str!("../tests/fixtures/collection_validation_options.hex").lines() {
            let bytes: Vec<u8> = line
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let command = case.get_document("command").unwrap();
            let mut options = Options::default();
            let result: Result<()> = (|| {
                for (field, value) in command {
                    options.field(field, value, case.get_str("kind").unwrap())?;
                }
                Ok(())
            })();
            if let Ok(expected) = case.get_document("error") {
                assert_eq!(
                    crate::codec::encode(&result.unwrap_err().response()).unwrap(),
                    crate::codec::encode(expected).unwrap(),
                    "{case:?}"
                );
            } else {
                result.unwrap();
                let previous = Document::new();
                let actual =
                    options.information(case.get_bool("modify").unwrap().then_some(&previous));
                assert_eq!(
                    crate::codec::encode(&actual).unwrap(),
                    crate::codec::encode(case.get_document("options").unwrap()).unwrap(),
                    "{case:?}"
                );
                assert_eq!(options.first(), case.get_str("first").ok(), "{case:?}");
            }
        }
    }
}
