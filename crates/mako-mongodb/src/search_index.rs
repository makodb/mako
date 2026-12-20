//! Search index management on a server without an external search service.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type},
    error::Result,
    request_fields::Fields,
    request_metadata,
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

pub(crate) const COMMANDS: &[(&str, &str)] = &[
    (
        "createSearchIndexes",
        "Command to create a search index. Only supported with Atlas.",
    ),
    (
        "dropSearchIndex",
        "Command to drop a search index. Only supported with Atlas.",
    ),
    (
        "listSearchIndexes",
        "Command to list search indexes. Only supported with Atlas.",
    ),
    (
        "updateSearchIndex",
        "Command to update a search index. Only supported with Atlas.",
    ),
];

fn check_type(path: &str, value: &Bson, kind: &str) -> Result<bool> {
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Ok(false);
    }
    match (kind, value) {
        ("object", Bson::Document(_)) | ("string", Bson::String(_) | Bson::RawString(_)) => {
            Ok(true)
        }
        _ => Err(wrong_type(path, value, kind)),
    }
}

fn models(value: &Bson) -> Result<()> {
    const PATH: &str = "createSearchIndexes.indexes";
    let entries = value
        .as_array()
        .ok_or_else(|| wrong_type(PATH, value, "array"))?;
    for (i, model) in entries.iter().enumerate() {
        if matches!(model, Bson::Null | Bson::Undefined) {
            continue;
        }
        let model = model
            .as_document()
            .ok_or_else(|| wrong_type(&format!("{PATH}.{i}"), model, "object"))?;
        let mut definition = false;
        for (key, value) in model {
            match key.as_str() {
                Some("definition") => {
                    definition =
                        check_type("createSearchIndexes.indexes.definition", value, "object")?
                }
                Some("name" | "type") => {
                    check_type(&format!("{PATH}.{key}"), value, "string")?;
                }
                _ => return Err(unknown(PATH, key)),
            }
        }
        if !definition {
            return Err(missing("createSearchIndexes.indexes.definition"));
        }
    }
    Ok(())
}

fn options(fields: &Fields<'_>, name: &str) -> Result<()> {
    let mut seen = HashSet::new();
    let mut indexes = false;
    let mut definition = false;
    for field in fields.0.iter().skip(1) {
        let value = field.value.as_ref();
        match field.name.as_str() {
            Some("indexes") if name == "createSearchIndexes" => {
                if field.is_null() {
                    continue;
                }
                models(value)?;
                indexes = true;
            }
            Some("id" | "name") if name != "createSearchIndexes" => {
                if !check_type(&format!("{name}.{}", field.name), value, "string")? {
                    continue;
                }
            }
            Some("definition") if name == "updateSearchIndex" => {
                if !check_type("updateSearchIndex.definition", value, "object")? {
                    continue;
                }
                definition = true;
            }
            Some(k) if request_metadata::FIELDS.contains(&k) => continue,
            _ => return Err(unknown(name, &field.name)),
        }
        field.check_duplicate(&mut seen, name)?;
    }
    if name == "createSearchIndexes" && !indexes {
        return Err(missing("createSearchIndexes.indexes"));
    }
    if name == "updateSearchIndex" && !definition {
        return Err(missing("updateSearchIndex.definition"));
    }
    Ok(())
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    name: &str,
    help: &str,
) -> Result<Document> {
    // The IDL parser consumes only the command body. The wire decoder
    // has already rejected collisions with document sequence names.
    let request = Request::parse(command, raw, name, false)?;
    options(&request.fields, name)?;
    request.collection()?;
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: {name} {help}"),"ok":1.0});
    }
    crate::operation::set_deadline(request.options(false)?);
    Err(crate::deployment_stage::search_disabled(true))
}
