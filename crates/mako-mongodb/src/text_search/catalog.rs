//! Normalize text index specifications to the durable _fts/_ftsx key
//! pattern. The weighted field list remains part of the index options.
use crate::error::{Error, Result};
use crate::index_spec::specification_context;
use crate::key::numeric_i32;
use bson::{Bson, Document, FieldName};
use std::collections::BTreeMap;

pub(crate) const OPTIONS: [&str; 4] = [
    "weights",
    "default_language",
    "language_override",
    "textIndexVersion",
];

pub(crate) fn is_text(spec: &Document) -> bool {
    spec.get_document("key")
        .is_ok_and(|pattern| pattern.values().any(|value| value.as_str() == Some("text")))
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::new(67, "CannotCreateIndex", reason)
}

pub(crate) fn check_option(spec: &Document, name: &str, value: &Bson) -> Result<()> {
    let kind = match name {
        "weights" if !matches!(value, Bson::Document(_) | Bson::String(_) | Bson::Array(_)) => {
            "an object"
        }
        "default_language" | "language_override" if value.as_str().is_none() => "a string",
        "textIndexVersion" if numeric_i32(value)?.is_none() => "a number",
        _ => return Ok(()),
    };
    let actual = crate::command::bson_type_name(value);
    Err(specification_context(
        spec,
        Error::new(
            14,
            "TypeMismatch",
            format!("The field '{name}' must be {kind}, but got {actual}"),
        ),
    ))
}

pub(crate) fn catalog(input: &Document, normalized: Document) -> Result<Document> {
    if !is_text(&normalized) {
        return Ok(normalized);
    }
    build(input, &normalized).map_err(|err| {
        let mut context = input.clone();
        if !context.contains_key("v") {
            context.insert("v", 2);
        }
        specification_context(&context, err)
    })
}

fn build(input: &Document, normalized: &Document) -> Result<Document> {
    let version = input
        .get("textIndexVersion")
        .map(numeric_i32)
        .transpose()?
        .flatten()
        .unwrap_or(3);
    if !(1..=3).contains(&version) {
        return Err(invalid(format!("bad textIndexVersion: {version}")));
    }
    let pattern = normalized.get_document("key").unwrap();
    let mut fields = BTreeMap::<FieldName, i32>::new();
    let mut key = Document::new();
    let mut text = false;
    let mut suffix = false;
    let mut components = pattern.iter().peekable();
    while let Some((name, kind)) = components.next() {
        if kind.as_str() == Some("text") {
            if suffix && version > 1 {
                return Err(invalid("'text' fields in index must all be adjacent"));
            }
            if name == "_fts" {
                if text {
                    return Err(invalid(
                        "text index with reserved fields _fts/_ftsx not allowed",
                    ));
                }
                let Some((extra, direction)) = components.next() else {
                    return Err(invalid("expected _ftsx after _fts"));
                };
                if extra != "_ftsx" {
                    return Err(invalid("expected _ftsx after _fts"));
                }
                if numeric_i32(direction)? != Some(1) {
                    return Err(invalid("expecting _ftsx:1"));
                }
                suffix = true;
            } else {
                fields.insert(name.clone(), 1);
            }
            if !text {
                key.insert("_fts", "text");
                key.insert("_ftsx", 1);
                text = true;
            }
        } else {
            if name == "_ftsx" || name == "_fts" {
                return Err(invalid(
                    "text index with reserved fields _fts/_ftsx not allowed",
                ));
            }
            if version > 1 && !matches!(crate::arithmetic::as_double(kind), Some(-1.) | Some(1.)) {
                return Err(invalid(
                    "expected value 1 or -1 for non-text key in compound index",
                ));
            }
            suffix |= text;
            key.insert(name, kind.clone());
        }
    }
    match input.get("weights") {
        Some(Bson::Document(weights)) => {
            for (field, value) in weights {
                let weight = numeric_i32(value)?
                    .ok_or_else(|| invalid("weight for text index needs numeric type"))?;
                if !(1..100000).contains(&weight) {
                    return Err(invalid(format!("text index weight must be in the exclusive interval (0,100000) but found: {weight}")));
                }
                fields.insert(field.clone(), weight);
            }
        }
        Some(Bson::String(v)) if v == "$**" => {
            fields.insert("$**".into(), 1);
        }
        None => (),
        _ => return Err(invalid("text index option 'weights' must be an object")),
    }
    if fields.is_empty() {
        return Err(invalid(
            "text index option 'weights' must specify fields or the wildcard",
        ));
    }
    let mut weights = Document::new();
    for (field, weight) in fields {
        if field.is_empty() {
            return Err(invalid("weight cannot be on an empty field"));
        }
        if field != "$**" {
            for part in field.split('.') {
                if part.is_empty() {
                    return Err(invalid("weight cannot have empty path component"));
                }
                if part.starts_with('$') {
                    return Err(invalid("weight cannot have path component with $ prefix"));
                }
            }
        }
        weights.insert(field, weight);
    }
    let language = input.get_str("default_language").unwrap_or("english");
    if version > 1 && super::language::Language::parse(language).is_none() {
        return Err(invalid("default_language is not valid"));
    }
    let override_name = input.get_str("language_override").unwrap_or("language");
    if override_name.is_empty() || override_name.starts_with('$') || override_name.contains('.') {
        return Err(invalid("language_override is not valid"));
    }
    let mut output = normalized.clone();
    output.insert("key", key);
    // The stored catalog preserves supplied options before appending defaults.
    for (name, value) in input {
        if matches!(
            name.as_str(),
            Some("weights" | "default_language" | "language_override")
        ) {
            output.insert(name, value.clone());
        }
    }
    output.insert("weights", weights);
    output.insert("default_language", language);
    output.insert("language_override", override_name);
    output.insert("textIndexVersion", version);
    Ok(output)
}

pub(crate) fn first_batch(spec: &mut Document) {
    if !is_text(spec) {
        return;
    }
    let mut typed = Document::new();
    for key in [
        "v",
        "key",
        "name",
        "background",
        "unique",
        "hidden",
        "partialFilterExpression",
        "sparse",
        "expireAfterSeconds",
    ]
    .into_iter()
    .chain(OPTIONS)
    .chain(["prepareUnique"])
    {
        if let Some(value) = spec.remove(key) {
            typed.insert(key, value);
        }
    }
    *spec = typed;
}
