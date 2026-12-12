//! JSON Schema object and BSON type constraints used by collection validators.
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    predicate::Types,
    value_view::ValueView,
};
use bson::{doc, Bson, Document, FieldName};

pub(super) struct Schema {
    types: Option<(Bson, Types)>,
    required: Vec<String>,
    properties: Vec<(FieldName, Schema)>,
}

impl Schema {
    pub fn parse(value: &Bson, depth: usize) -> Result<Self> {
        if depth > 100 {
            return Err(Error::new(
                17280,
                "Overflow",
                "schema exceeds maximum nesting depth",
            ));
        }
        let document = value
            .as_document()
            .ok_or_else(|| Error::new(14, "TypeMismatch", "$jsonSchema must be an object"))?;
        let mut schema = Self {
            types: None,
            required: Vec::new(),
            properties: Vec::new(),
        };
        for (field, value) in document {
            match field.as_str() {
                Some("bsonType") => {
                    let types = Types::parse(value).map_err(|mut error| {
                        if let Some(name) = std::str::from_utf8(&error.message)
                            .ok()
                            .and_then(|message| message.strip_prefix("unknown type name: "))
                        {
                            error.message = format!("Unknown type name alias: {name}").into_bytes();
                        }
                        error
                    })?;
                    schema.types = Some((value.clone(), types));
                }
                Some("required") => {
                    let names = value.as_array().ok_or_else(|| {
                        Error::new(
                            14,
                            "TypeMismatch",
                            "$jsonSchema keyword 'required' must be an array",
                        )
                    })?;
                    for name in names {
                        let name = name.as_str().ok_or_else(|| {
                            Error::new(
                                14,
                                "TypeMismatch",
                                "$jsonSchema keyword 'required' must be an array of strings",
                            )
                        })?;
                        if schema.required.iter().any(|existing| existing == name) {
                            return Err(Error::new(
                                9,
                                "FailedToParse",
                                "$jsonSchema keyword 'required' has duplicate entries",
                            ));
                        }
                        schema.required.push(name.into());
                    }
                    schema.required.sort();
                }
                Some("properties") => {
                    let properties = value.as_document().ok_or_else(|| {
                        Error::new(
                            14,
                            "TypeMismatch",
                            "$jsonSchema keyword 'properties' must be an object",
                        )
                    })?;
                    for (name, schema_value) in properties {
                        schema
                            .properties
                            .push((name.clone(), Self::parse(schema_value, depth + 1)?));
                    }
                    schema
                        .properties
                        .sort_by(|(left, _), (right, _)| left.cmp(right));
                }
                Some("title" | "description") => {
                    if value.as_str().is_none() {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            format!("$jsonSchema keyword '{field}' must be a string"),
                        ));
                    }
                }
                _ => {
                    return Err(Error::unsupported(format!(
                        "JSON Schema keyword '{field}' is not implemented"
                    )))
                }
            }
        }
        Ok(schema)
    }

    pub fn failures(&self, value: &Bson) -> Result<Vec<Document>> {
        let mut failures = Vec::new();
        if let Some((specified, types)) = &self.types {
            if !types.matches_code(ValueView::Bson(value).type_code()) {
                failures.push(doc! {"operatorName":"bsonType", "specifiedAs":{"bsonType":specified}, "reason":"type did not match", "consideredValue":value, "consideredType":bson_type_name(value)});
            }
        }
        if let Some(document) = value.as_document() {
            let mut properties = Vec::new();
            for (name, schema) in &self.properties {
                if let Some(value) = document.get(name) {
                    let details = schema.failures(value)?;
                    if !details.is_empty() {
                        properties.push(doc! {"propertyName":Bson::from_string_bytes(name.as_bytes().to_vec()), "details": details});
                    }
                }
            }
            if !properties.is_empty() {
                failures
                    .push(doc! {"operatorName":"properties", "propertiesNotSatisfied":properties});
            }
            let missing: Vec<_> = self
                .required
                .iter()
                .filter(|name| !document.contains_key(name.as_str()))
                .cloned()
                .collect();
            if !missing.is_empty() {
                failures.push(doc! {"operatorName":"required", "specifiedAs":{"required":&self.required}, "missingProperties":missing});
            }
        }
        Ok(failures)
    }
}
