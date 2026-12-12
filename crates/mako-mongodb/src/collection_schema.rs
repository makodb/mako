//! MongoDB's JSON Schema dialect, shared by query and collection validation.
use crate::{
    command::bson_type_name,
    compare::{compare, is_nan},
    error::{Error, Result},
    predicate::Types,
    regex::Regex,
};
use bson::{Bson, Document, FieldName};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

#[path = "collection_schema_equality.rs"]
mod equality;
#[path = "collection_schema_eval.rs"]
mod evaluation;

#[derive(Clone)]
pub(crate) struct Schema {
    source: Document,
    root: bool,
    enum_keys: BTreeSet<Vec<u8>>,
    types: Option<(&'static str, Types)>,
    required: Vec<String>,
    properties: BTreeMap<FieldName, Schema>,
    patterns: Vec<(FieldName, Regex, Schema)>,
    pattern: Option<Regex>,
    items: Vec<Schema>,
    tuple: bool,
    additional_items: Option<Box<Schema>>,
    additional_properties: Option<Box<Schema>>,
    dependencies: BTreeMap<FieldName, Dependency>,
    groups: BTreeMap<String, Vec<Schema>>,
}
#[derive(Clone)]
enum Dependency {
    Names(Vec<String>),
    Schema(Box<Schema>),
}
fn mismatch(message: impl Into<String>) -> Error {
    Error::new(14, "TypeMismatch", message.into())
}
fn parse_error(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message.into())
}
fn keyword(field: &str, requirement: &str) -> Error {
    mismatch(format!(
        "$jsonSchema keyword '{field}' must be {requirement}"
    ))
}
fn numeric(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    )
}
fn size(field: &str, value: &Bson) -> Result<i64> {
    let number = crate::key::numeric_integer(value).ok().flatten();
    if let Some(number) = number {
        if number >= 0 {
            return Ok(number);
        }
    }
    let prefix = if !numeric(value) {
        "Expected a number in: "
    } else if number.is_some() {
        "Expected a non-negative number in: "
    } else if matches!(value,Bson::Double(v) if v.is_nan()) {
        "Expected an integer, but found NaN in: "
    } else if matches!(value, Bson::Decimal128(_))
        || matches!(value,Bson::Double(v) if !v.is_finite() || *v < i64::MIN as f64 || *v >= -(i64::MIN as f64))
    {
        "Cannot represent as a 64-bit integer: "
    } else {
        "Expected an integer: "
    };
    let mut message = format!("{prefix}{field}: ").into_bytes();
    crate::bson_diagnostic::value(&mut message, value)?;
    Err(Error::from_bytes(9, "FailedToParse", message))
}
fn parse_types(field: &'static str, value: &Bson) -> Result<Types> {
    let values = match value {
        Bson::String(_) => std::slice::from_ref(value),
        Bson::Array(values) => values.as_slice(),
        _ => return Err(keyword(field, "either a string or an array of strings")),
    };
    if values.is_empty() {
        return Err(parse_error(format!(
            "$jsonSchema keyword '{field}' must name at least one type"
        )));
    }
    let mut names = BTreeSet::new();
    let mut translated = Vec::new();
    for value in values {
        let name = value.as_str().ok_or_else(|| {
            mismatch(format!(
                "$jsonSchema keyword '{field}' array elements must be strings"
            ))
        })?;
        if !names.insert(name) {
            return Err(parse_error(format!(
                "$jsonSchema keyword '{field}' has duplicate value: {name}"
            )));
        }
        let alias = if field == "type" {
            match name {
                "integer" => {
                    return Err(parse_error(
                        "$jsonSchema type 'integer' is not currently supported.",
                    ))
                }
                "boolean" => "bool",
                "object" | "array" | "string" | "number" | "null" => name,
                _ => return Err(Error::bad_value(format!("Unknown type name alias: {name}"))),
            }
        } else {
            name
        };
        translated.push(Bson::String(alias.into()));
    }
    Types::parse(&Bson::Array(translated)).map_err(|mut error| {
        if let Some(name) = std::str::from_utf8(&error.message)
            .ok()
            .and_then(|s| s.strip_prefix("unknown type name: "))
        {
            error.message = format!("Unknown type name alias: {name}").into_bytes();
        }
        error
    })
}

impl Schema {
    pub fn parse(value: &Bson, depth: usize) -> Result<Self> {
        Self::parse_inner(value, depth, true)
    }
    fn parse_inner(value: &Bson, depth: usize, root: bool) -> Result<Self> {
        if depth > 100 {
            return Err(Error::new(
                17280,
                "Overflow",
                "schema exceeds maximum nesting depth",
            ));
        }
        let source = value
            .as_document()
            .ok_or_else(|| mismatch("$jsonSchema must be an object"))?;
        let mut schema = Self {
            source: source.clone(),
            root,
            enum_keys: BTreeSet::new(),
            types: None,
            required: Vec::new(),
            properties: BTreeMap::new(),
            patterns: Vec::new(),
            pattern: None,
            items: Vec::new(),
            tuple: false,
            additional_items: None,
            additional_properties: None,
            dependencies: BTreeMap::new(),
            groups: BTreeMap::new(),
        };
        // Reject unknown and unsupported keywords in source order, then validate
        // recognized constraints in MongoDB's fixed parser phases. Source BSON
        // remains untouched for catalog options and validation diagnostics.
        const ORDER: &[&str] = &[
            "description",
            "title",
            "type",
            "bsonType",
            "pattern",
            "maxLength",
            "minLength",
            "multipleOf",
            "exclusiveMaximum",
            "maximum",
            "exclusiveMinimum",
            "minimum",
            "minItems",
            "maxItems",
            "uniqueItems",
            "items",
            "additionalItems",
            "required",
            "properties",
            "patternProperties",
            "additionalProperties",
            "minProperties",
            "maxProperties",
            "dependencies",
            "allOf",
            "anyOf",
            "oneOf",
            "not",
            "enum",
        ];
        let mut keywords = source.iter().collect::<Vec<_>>();
        let fields = source.source_field_names().map_or_else(
            || source.keys().collect::<Vec<_>>(),
            |names| names.iter().collect(),
        );
        let mut seen = BTreeSet::new();
        for field in fields {
            let name = field.as_str().unwrap_or("");
            if !ORDER.contains(&name) {
                return Err(parse_error(
                    if matches!(
                        name,
                        "$ref" | "$schema" | "default" | "definitions" | "format" | "id"
                    ) {
                        format!("$jsonSchema keyword '{name}' is not currently supported")
                    } else {
                        format!("Unknown $jsonSchema keyword: {field}")
                    },
                ));
            }
            if !seen.insert(field) {
                return Err(parse_error(format!(
                    "Duplicate $jsonSchema keyword: {field}"
                )));
            }
        }
        keywords.sort_by_key(|(field, _)| {
            ORDER
                .iter()
                .position(|name| field.as_str() == Some(*name))
                .unwrap()
        });
        for (field, value) in keywords {
            let name = field.as_str().unwrap_or("");
            match name {
                "type" | "bsonType" => {
                    if source.contains_key("type") && source.contains_key("bsonType") {
                        return Err(parse_error(
                            "Cannot specify both $jsonSchema keywords 'type' and 'bsonType'",
                        ));
                    }
                    let name = if name == "type" { "type" } else { "bsonType" };
                    schema.types = Some((name, parse_types(name, value)?));
                }
                "title" | "description" => {
                    if value.as_str().is_none() {
                        return Err(keyword(name, "of type string"));
                    }
                }
                "minimum" | "maximum" | "multipleOf" => {
                    if !numeric(value) {
                        return Err(keyword(name, "a number"));
                    }
                    if name == "multipleOf"
                        && !is_nan(value)
                        && compare(value, &Bson::Int32(0))? != Ordering::Greater
                    {
                        return Err(parse_error(
                            "$jsonSchema keyword 'multipleOf' must have a positive value",
                        ));
                    }
                    if name == "multipleOf" && !root && schema.numeric_allowed() {
                        if let Some(divisor) = source.get("multipleOf") {
                            if is_nan(divisor) {
                                return Err(Error::bad_value("divisor cannot be NaN"));
                            }
                            if matches!(divisor,Bson::Double(number) if number.is_infinite())
                                || matches!(divisor,Bson::Decimal128(number) if (u128::from_le_bytes(number.bytes()) >> 122) & 31 == 30)
                            {
                                return Err(Error::bad_value("divisor cannot be infinite"));
                            }
                        }
                    }
                }
                "exclusiveMinimum" | "exclusiveMaximum" => {
                    let bound = if name == "exclusiveMinimum" {
                        "minimum"
                    } else {
                        "maximum"
                    };
                    if !source.contains_key(bound) {
                        return Err(parse_error(format!(
                            "$jsonSchema keyword '{bound}' must be a present if {name} is present"
                        )));
                    }
                    if value.as_bool().is_none() {
                        return Err(keyword(name, "a boolean"));
                    }
                }
                "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties"
                | "maxProperties" => {
                    size(name, value)?;
                }
                "uniqueItems" => {
                    if value.as_bool().is_none() {
                        return Err(keyword(name, "a boolean"));
                    }
                }
                "pattern" => {
                    let pattern = value.as_str().ok_or_else(|| keyword(name, "a string"))?;
                    // A root schema always examines an object; its string constraint is discarded.
                    if !root {
                        schema.pattern = Some(Regex::new(pattern, "")?);
                    }
                }
                "required" | "enum" => {
                    let values = value.as_array().ok_or_else(|| {
                        keyword(
                            name,
                            &format!(
                                "an array, but found an element of type {}",
                                bson_type_name(value)
                            ),
                        )
                    })?;
                    if values.is_empty() {
                        return Err(parse_error(format!(
                            "$jsonSchema keyword '{name}' cannot be an empty array"
                        )));
                    }
                    for value in values {
                        if name == "required" {
                            let text = value.as_str().ok_or_else(|| {
                                keyword(
                                    name,
                                    &format!(
                                        "an array of strings, but found an element of type: {}",
                                        bson_type_name(value)
                                    ),
                                )
                            })?;
                            if schema.required.iter().any(|s| s == text) {
                                return Err(parse_error("$jsonSchema keyword 'required' array cannot contain duplicate values"));
                            }
                            schema.required.push(text.into());
                        } else {
                            if !schema.enum_keys.insert(equality::key(value)?) {
                                return Err(parse_error("$jsonSchema keyword 'enum' array cannot contain duplicate values."));
                            }
                        }
                    }
                    schema.required.sort();
                }
                "properties" | "patternProperties" => {
                    let properties = value
                        .as_document()
                        .ok_or_else(|| keyword(name, "an object"))?;
                    for (property, value) in properties {
                        if value.as_document().is_none() {
                            return Err(mismatch(format!("Nested schema for $jsonSchema property '{property}' must be an object")));
                        }
                        let child = Self::parse_inner(value, depth + 1, false)?;
                        if name == "properties" {
                            schema.properties.insert(property.clone(), child);
                        } else {
                            let text = std::str::from_utf8(property.as_bytes())
                                .map_err(|_| Error::bad_value("invalid regular expression"))?;
                            schema.patterns.push((
                                property.clone(),
                                Regex::new(text, "").map_err(|error| {
                                    let message = String::from_utf8_lossy(&error.message);
                                    Error::bad_value(format!(
                                        "Invalid regular expression: {}",
                                        message
                                            .strip_prefix("Regular expression is invalid: ")
                                            .unwrap_or(&message)
                                    ))
                                })?,
                                child,
                            ));
                        }
                    }
                    schema.patterns.sort_by(|a, b| a.0.cmp(&b.0));
                }
                "items" => match value {
                    Bson::Document(_) => {
                        schema
                            .items
                            .push(Self::parse_inner(value, depth + 1, false)?)
                    }
                    Bson::Array(values) => {
                        schema.tuple = true;
                        for value in values {
                            if value.as_document().is_none() {
                                return Err(mismatch(format!("$jsonSchema keyword 'items' requires that each element of the array is an object, but found a {}",bson_type_name(value))));
                            }
                            schema
                                .items
                                .push(Self::parse_inner(value, depth + 1, false)?);
                        }
                    }
                    _ => {
                        return Err(keyword(
                            name,
                            &format!("an array or an object, not {}", bson_type_name(value)),
                        ))
                    }
                },
                "additionalItems" | "additionalProperties" => {
                    let child = match value {
                        Bson::Boolean(_) => None,
                        Bson::Document(_) => {
                            Some(Box::new(Self::parse_inner(value, depth + 1, false)?))
                        }
                        _ => {
                            return Err(keyword(
                                name,
                                &if name == "additionalItems" {
                                    format!(
                                        "either an object or a boolean, but got a {}",
                                        bson_type_name(value)
                                    )
                                } else {
                                    "an object or a boolean".into()
                                },
                            ))
                        }
                    };
                    if name == "additionalItems" {
                        schema.additional_items = child;
                    } else {
                        schema.additional_properties = child;
                    }
                }
                "allOf" | "anyOf" | "oneOf" => {
                    let values = value.as_array().ok_or_else(|| keyword(name, "an array"))?;
                    if values.is_empty() {
                        return Err(Error::bad_value(format!(
                            "$jsonSchema keyword '{name}' must be a non-empty array"
                        )));
                    }
                    let mut children = Vec::new();
                    for value in values {
                        if value.as_document().is_none() {
                            return Err(keyword(name, "an array of objects"));
                        }
                        children.push(Self::parse_inner(value, depth + 1, root)?);
                    }
                    schema.groups.insert(name.into(), children);
                }
                "not" => {
                    if value.as_document().is_none() {
                        return Err(keyword(
                            name,
                            &format!(
                                "an object, but found an element of type {}",
                                bson_type_name(value)
                            ),
                        ));
                    }
                    schema.groups.insert(
                        name.into(),
                        vec![Self::parse_inner(value, depth + 1, root)?],
                    );
                }
                "dependencies" => {
                    let values = value
                        .as_document()
                        .ok_or_else(|| keyword(name, "an object"))?;
                    for (property, value) in values {
                        let dependency=match value {
                            Bson::Document(_)=>Dependency::Schema(Box::new(Self::parse_inner(value,depth+1,root)?)),
                            Bson::Array(values)=>{
                                if values.is_empty(){return Err(parse_error(format!("property '{property}' in $jsonSchema keyword 'dependencies' cannot be an empty array")));}
                                let mut names=Vec::new();
                                for value in values {
                                    let name=value.as_str().ok_or_else(||mismatch(format!("array '{property}' in $jsonSchema keyword 'dependencies' must contain only strings")))?;
                                    if names.iter().any(|s|s==name){return Err(parse_error(format!("array '{property}' in $jsonSchema keyword 'dependencies' contains duplicate element: {name}")));}
                                    names.push(name.to_owned());
                                }
                                Dependency::Names(names)
                            }
                            _=>return Err(mismatch(format!("property '{property}' in $jsonSchema keyword 'dependencies' must be either an object or an array"))),
                        };
                        schema.dependencies.insert(property.clone(), dependency);
                    }
                }
                "$ref" | "$schema" | "default" | "definitions" | "format" | "id" => {
                    return Err(parse_error(format!(
                        "$jsonSchema keyword '{name}' is not currently supported"
                    )))
                }
                _ => return Err(parse_error(format!("Unknown $jsonSchema keyword: {field}"))),
            }
        }
        Ok(schema)
    }
    fn accepts(&self, code: u8) -> bool {
        self.types
            .as_ref()
            .is_none_or(|(_, types)| types.matches_code(code))
    }
    fn numeric_allowed(&self) -> bool {
        [1, 16, 18, 19].into_iter().any(|code| self.accepts(code))
    }
    pub fn constant_failure(&self) -> Option<Document> {
        (self.root && !self.accepts(3)).then(||bson::doc!{"operatorName":"$jsonSchema","specifiedAs":{"$jsonSchema":&self.source},"reason":"expression always evaluates to false"})
    }
    pub fn source(&self) -> &Document {
        &self.source
    }
    pub fn annotate(&self, document: &mut Document) {
        for name in ["title", "description"] {
            if let Some(value) = self.source.get(name) {
                document.insert(name, value.clone());
            }
        }
    }
}

#[cfg(test)]
#[path = "collection_schema_tests.rs"]
mod tests;
