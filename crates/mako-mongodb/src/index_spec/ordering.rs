//! Index collations are resolved after the collection is known. A simple
//! override produces no catalog field. The persisted form contains every
//! comparison option and the version of ICU that produced the keys.
use super::specification_context;
use crate::bson_diagnostic::document;
use crate::collation::Collation;
use crate::error::{Error, Result};
use bson::{doc, Bson, Document};

pub(super) fn check(input: &Document, value: &Bson) -> Result<()> {
    let Some(spec) = value.as_document() else {
        return Err(specification_context(
            input,
            Error::new(
                14,
                "TypeMismatch",
                format!(
                    "The field 'collation' must be an object, but got {}",
                    crate::command::bson_type_name(value)
                ),
            ),
        ));
    };
    if spec.is_empty() {
        return Err(specification_context(
            input,
            Error::bad_value("The field 'collation' cannot be an empty object."),
        ));
    }
    Ok(())
}

pub(super) fn check_version(input: &Document, version: i32) -> Result<()> {
    if version == 1 && input.contains_key("collation") {
        let mut message = b"Invalid index specification ".to_vec();
        document(&mut message, input)?;
        message.extend_from_slice(b"; cannot create an index with the 'collation' option and v=1");
        return Err(Error::from_bytes(67, "CannotCreateIndex", message));
    }
    Ok(())
}

fn add_context(input: &Document, version: i32, error: Error) -> Result<Error> {
    let mut message =
        b"failed to add collation information to index spec for index creation: ".to_vec();
    let mut spec = input.clone();
    if !spec.contains_key("v") {
        spec.insert("v", version);
    }
    document(&mut message, &spec)?;
    Ok(error.with_context_bytes(&message))
}

pub(super) fn resolve(
    input: &Document,
    mut output: Document,
    default: Option<&Document>,
) -> Result<Document> {
    let version = output.get_i32("v").expect("normalized version");
    let explicit = match input.get_document("collation") {
        Ok(spec) => match Collation::parse(spec) {
            Ok(ordering) => Some(ordering),
            Err(error) => return Err(add_context(input, version, error)?),
        },
        Err(_) => None,
    };
    let selected = match &explicit {
        Some(ordering) => ordering.spec(),
        None if version == 1 => None,
        None => default,
    };
    if output.get_str("name") == Ok("_id_") && selected != default {
        let simple = doc! {"locale": "simple"};
        let mut message =
            b"The _id index must have the same collation as the collection. Index collation: "
                .to_vec();
        document(&mut message, selected.unwrap_or(&simple))?;
        message.extend_from_slice(b", collection collation: ");
        document(&mut message, default.unwrap_or(&simple))?;
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    let Some(spec) = selected else {
        return Ok(output);
    };
    let key = output.get_document("key").expect("normalized pattern");
    if let Some(kind) = key
        .values()
        .filter_map(Bson::as_str)
        .find(|kind| matches!(*kind, "text" | "2d" | "2dsphere_bucket"))
    {
        let mut described = input.clone();
        described.remove("collation");
        if let Ok(original) = described.get_document_mut("originalSpec") {
            original.remove("collation");
            if !original.contains_key("v") {
                original.insert("v", version);
            }
            original.insert("collation", spec);
        }
        if !described.contains_key("v") {
            described.insert("v", version);
        }
        described.insert("collation", spec);
        let mut message = format!("Index type '{kind}' does not support collation: ").into_bytes();
        document(&mut message, spec)?;
        return Err(specification_context(
            &described,
            Error::from_bytes(67, "CannotCreateIndex", message),
        ));
    }
    output.insert("collation", spec);
    Ok(output)
}
