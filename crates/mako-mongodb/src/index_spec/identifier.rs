//! Explicit create.idIndex specifications share key and option checks with
//! createIndexes, but use the collection command's validation order and errors.
use super::*;
use crate::bson_diagnostic::{document, value as describe};
use crate::collation::Collation;

fn mismatch(name: &str, expected: &str, value: &Bson) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "The field '{name}' must be {expected}, but got {}",
            crate::command::bson_type_name(value)
        ),
    )
}

fn invalid(input: &Document, reason: &str) -> Result<Error> {
    let mut message = b"Invalid index specification ".to_vec();
    document(&mut message, input)?;
    message.extend_from_slice(b"; ");
    message.extend_from_slice(reason.as_bytes());
    Ok(Error::from_bytes(67, "CannotCreateIndex", message))
}

fn version(input: &Document, value: &Bson) -> Result<i32> {
    if !numeric(value) {
        return Err(mismatch("v", "a number", value));
    }
    let number = number_double(value);
    if number.fract() != 0.0 || number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        let mut message =
            b"Index version must be representable as a 32-bit integer, but got ".to_vec();
        describe(&mut message, value)?;
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    let version = number as i32;
    if !matches!(version, 1 | 2) {
        return Err(invalid(
            input,
            &format!("cannot create an index with v={version}"),
        )?);
    }
    Ok(version)
}

fn required<T>(value: Option<T>, field: &str) -> Result<T> {
    value.ok_or_else(|| {
        Error::new(
            9,
            "FailedToParse",
            format!("The '{field}' field is a required property of an index specification"),
        )
    })
}

pub(super) fn key(pattern: &Document) -> Result<()> {
    if pattern.len() != 1
        || !pattern.contains_key("_id")
        || crate::compare::compare(&pattern["_id"], &Bson::Int32(1))? != Ordering::Equal
    {
        let mut message = b"The field 'key' for an _id index must be {_id: 1}, but got ".to_vec();
        document(&mut message, pattern)?;
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    Ok(())
}

pub(crate) fn create(
    input: &Document,
    view: bool,
    automatic: bool,
    default: Option<&Document>,
) -> Result<i32> {
    if view || automatic {
        let option = if view { "viewOn" } else { "autoIndexId" };
        let mut message = format!("'idIndex' is not allowed with '{option}': ").into_bytes();
        document(&mut message, input)?;
        return Err(Error::from_bytes(72, "InvalidOptions", message));
    }
    validate_fields(input)?;
    let mut v = 2;
    let mut pattern = None;
    let mut name = None;
    let mut locale = None;
    for (field, value) in input {
        let field = field.as_str().expect("validated index field");
        match field {
            "v" => v = version(input, value)?,
            "name" => {
                name = Some(
                    value
                        .as_str()
                        .ok_or_else(|| mismatch(field, "a string", value))?,
                )
            }
            "key" => {
                let key = value
                    .as_document()
                    .ok_or_else(|| mismatch(field, "an object", value))?;
                key_pattern(key, true)?;
                pattern = Some(key);
            }
            "collation" => {
                let spec = value
                    .as_document()
                    .ok_or_else(|| mismatch(field, "an object", value))?;
                if spec.is_empty() {
                    return Err(Error::bad_value(
                        "The field 'collation' cannot be an empty object.",
                    ));
                }
                locale = Some(spec);
            }
            "unique" | "sparse" | "background" | "prepareUnique" | "clustered" => {
                let Ok(enabled) = flag(value, field) else {
                    let mut message =
                        format!("The field '{field} has value {field}: ").into_bytes();
                    describe(&mut message, value)?;
                    message.extend_from_slice(b", which is not convertible to bool");
                    return Err(Error::from_bytes(14, "TypeMismatch", message));
                };
                if field == "clustered" && !enabled {
                    return Err(Error::new(
                        6492800,
                        "Location6492800",
                        "Value 'false' for field 'clustered' is invalid",
                    ));
                }
            }
            "hidden" if value.as_bool().is_none() => return Err(mismatch("name", "a bool", value)),
            "partialFilterExpression" | "weights" if value.as_document().is_none() => {
                return Err(mismatch(field, "an object", value));
            }
            _ => {}
        }
    }
    ordering::check_version(input, v)?;
    let pattern = required(pattern, "key")?;
    let name = required(name, "name")?;
    if input.contains_key("weights") && !text::is_text(input) {
        return Err(invalid(
            input,
            "the field 'weights' can only be specified with text indexes",
        )?);
    }
    if input.contains_key("clustered") && !input.contains_key("unique") {
        return Err(cannot_create(
            "The 'unique' field is required when 'clustered' is specified",
        ));
    }
    if input.contains_key("wildcardProjection") && !wildcard::is_wildcard(input) {
        return Err(Error::bad_value(
            "The field 'wildcardProjection' is only allowed in 'wildcard' indexes",
        ));
    }
    identifier_fields(input, v)?;
    key(pattern)?;
    let explicit = locale.map(Collation::parse).transpose()?;
    let selected = match &explicit {
        Some(order) => order.spec(),
        None if v == 1 => None,
        None => default,
    };
    if selected != default {
        return Err(Error::bad_value(
            "'idIndex' must have the same collation as the collection.",
        ));
    }
    if name.is_empty() || name.contains('\0') {
        let mut spec = input.clone();
        spec.remove("collation");
        if !spec.contains_key("v") {
            spec.insert("v", v);
        }
        if let Some(locale) = selected {
            spec.insert("collation", locale);
        }
        let reason = if name.is_empty() {
            "index name cannot be empty"
        } else {
            "index name cannot contain NUL bytes"
        };
        return Err(specification_context(&spec, cannot_create(reason)));
    }
    Ok(v)
}
