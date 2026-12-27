//! The write executor reports the parsed statement, with its IDL defaults,
//! while the surrounding request retains the original command for cursors.
use bson::{doc, Bson, Document};

fn copy(source: &Document, target: &mut Document, fields: &[&str]) {
    for field in fields {
        if let Some(value) = source.get(field) {
            if !matches!(value, Bson::Null | Bson::Undefined) {
                target.insert(*field, value.clone());
            }
        }
    }
}

pub(crate) fn ordinary(statement: &Document, update: bool, multi: bool, upsert: bool) -> Document {
    let mut command = Document::new();
    if update {
        copy(
            statement,
            &mut command,
            &["q", "u", "c", "sort", "arrayFilters", "hint"],
        );
        command.insert("multi", multi);
        command.insert("upsert", upsert);
        copy(statement, &mut command, &["collation"]);
    } else {
        copy(statement, &mut command, &["q"]);
        command.insert("limit", i32::from(!multi));
        copy(statement, &mut command, &["collation", "hint"]);
    }
    command
}

pub(crate) fn bulk(
    statement: &Document,
    kind: &str,
    namespace: usize,
    multi: bool,
    upsert: bool,
) -> Document {
    let mut command = doc! {kind: namespace as i32};
    if kind == "insert" {
        copy(statement, &mut command, &["document"]);
    } else {
        copy(statement, &mut command, &["filter"]);
        command.insert("multi", multi);
        if kind == "update" {
            copy(statement, &mut command, &["updateMods"]);
            command.insert("upsert", upsert);
            copy(statement, &mut command, &["arrayFilters", "constants"]);
        }
        copy(statement, &mut command, &["collation", "hint", "sort"]);
    }
    command
}
