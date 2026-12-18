//! Locate schema objects whose duplicate keywords belong to the query parser.
use bson::{spec::ElementType, RawArray, RawBsonRef, RawDocument};
use std::{collections::HashSet, io};

fn invalid(error: impl std::fmt::Display) -> io::Error {
    super::invalid(error.to_string())
}

fn child_documents(array: &RawArray) -> io::Result<Vec<&RawDocument>> {
    let raw = RawDocument::from_bytes(array.as_bytes()).map_err(invalid)?;
    let mut result = Vec::new();
    for element in raw.iter_elements() {
        let element = element.map_err(invalid)?;
        if element.element_type() == ElementType::EmbeddedDocument {
            result.push(
                element
                    .value()
                    .map_err(invalid)?
                    .as_document()
                    .expect("document"),
            );
        }
    }
    Ok(result)
}

pub(super) fn documents(command: &RawDocument) -> io::Result<HashSet<usize>> {
    let mut result = HashSet::new();
    command_documents(command, &mut result, 0)?;
    Ok(result)
}

// Sequence sections may precede the command body. Their registered field names
// identify write-statement grammar without treating literal documents as queries.
pub(super) fn sequence_documents(
    document: &RawDocument,
    name: &[u8],
) -> io::Result<HashSet<usize>> {
    let mut result = HashSet::new();
    match name {
        b"updates" => update_documents(document, "q", "u", &mut result, 0)?,
        b"deletes" => query_field(document, "q", &mut result, 0)?,
        b"ops" => bulk_documents(document, &mut result, 0)?,
        _ => {}
    }
    Ok(result)
}

fn query_field(
    document: &RawDocument,
    field: &str,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if let Ok(query) = document.get_document(field) {
        query_documents(query, result, depth + 1)?;
    }
    Ok(())
}

fn command_documents(
    command: &RawDocument,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if depth > super::MAX_WIRE_DEPTH {
        return Ok(());
    }
    let name = command
        .iter_elements()
        .next()
        .transpose()
        .map_err(invalid)?;
    match name.map(|field| field.key_bytes()) {
        Some(b"create" | b"collMod") => {
            query_field(command, "validator", result, depth)?;
            pipeline_field(command, "pipeline", result, depth)?;
        }
        Some(b"find" | b"listCollections" | b"listDatabases") => {
            query_field(command, "filter", result, depth)?
        }
        Some(b"count" | b"distinct") => query_field(command, "query", result, depth)?,
        Some(b"findAndModify" | b"findandmodify") => {
            update_documents(command, "query", "update", result, depth)?
        }
        Some(b"aggregate") => pipeline_field(command, "pipeline", result, depth)?,
        Some(b"update") => {
            if let Ok(statements) = command.get_array("updates") {
                for statement in child_documents(statements)? {
                    update_documents(statement, "q", "u", result, depth + 2)?;
                }
            }
        }
        Some(b"delete") => {
            if let Ok(statements) = command.get_array("deletes") {
                for statement in child_documents(statements)? {
                    query_field(statement, "q", result, depth + 2)?;
                }
            }
        }
        Some(b"bulkWrite") => {
            if let Ok(statements) = command.get_array("ops") {
                for statement in child_documents(statements)? {
                    bulk_documents(statement, result, depth + 2)?;
                }
            }
        }
        Some(b"explain") => {
            if let Ok(command) = command.get_document("explain") {
                command_documents(command, result, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn bulk_documents(
    statement: &RawDocument,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    let name = statement
        .iter_elements()
        .next()
        .transpose()
        .map_err(invalid)?;
    match name.map(|field| field.key_bytes()) {
        Some(b"update") => update_documents(statement, "filter", "updateMods", result, depth)?,
        Some(b"delete") => query_field(statement, "filter", result, depth)?,
        _ => {}
    }
    Ok(())
}

fn update_documents(
    statement: &RawDocument,
    filter: &str,
    update: &str,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    query_field(statement, filter, result, depth)?;
    if let Ok(filters) = statement.get_array("arrayFilters") {
        for filter in child_documents(filters)? {
            query_documents(filter, result, depth + 2)?;
        }
    }
    if let Ok(update) = statement.get_document(update) {
        if let Ok(fields) = update.get_document("$pull") {
            for element in fields.iter_elements() {
                let element = element.map_err(invalid)?;
                if element.element_type() == ElementType::EmbeddedDocument {
                    query_documents(
                        element
                            .value()
                            .map_err(invalid)?
                            .as_document()
                            .expect("document"),
                        result,
                        depth + 3,
                    )?;
                }
            }
        }
    } else {
        pipeline_field(statement, update, result, depth)?;
    }
    Ok(())
}

fn pipeline_field(
    document: &RawDocument,
    field: &str,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if let Ok(pipeline) = document.get_array(field) {
        pipeline_documents(pipeline, result, depth + 1)?;
    }
    Ok(())
}

fn pipeline_documents(
    pipeline: &RawArray,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if depth > super::MAX_WIRE_DEPTH {
        return Ok(());
    }
    for stage in child_documents(pipeline)? {
        query_field(stage, "$match", result, depth + 1)?;
        for name in ["$lookup", "$unionWith"] {
            if let Ok(branch) = stage.get_document(name) {
                pipeline_field(branch, "pipeline", result, depth + 2)?;
            }
        }
        if let Ok(facets) = stage.get_document("$facet") {
            for element in facets.iter_elements() {
                let element = element.map_err(invalid)?;
                if element.element_type() == ElementType::Array {
                    pipeline_documents(
                        element.value().map_err(invalid)?.as_array().expect("array"),
                        result,
                        depth + 3,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn query_documents(
    query: &RawDocument,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if depth > super::MAX_WIRE_DEPTH {
        return Ok(());
    }
    for element in query.iter_elements() {
        let element = element.map_err(invalid)?;
        if !matches!(
            element.element_type(),
            ElementType::EmbeddedDocument | ElementType::Array
        ) {
            continue;
        }
        let value = element.value().map_err(invalid)?;
        match (element.key_bytes(), value) {
            (b"$jsonSchema", RawBsonRef::Document(schema)) => {
                schema_documents(schema, result, depth + 1)?;
            }
            (b"$and" | b"$or" | b"$nor", RawBsonRef::Array(values)) => {
                for query in child_documents(values)? {
                    query_documents(query, result, depth + 2)?;
                }
            }
            (name, RawBsonRef::Document(operators)) if !name.starts_with(b"$") => {
                operator_documents(operators, result, depth + 1)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn operator_documents(
    operators: &RawDocument,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if depth > super::MAX_WIRE_DEPTH {
        return Ok(());
    }
    for element in operators.iter_elements() {
        let element = element.map_err(invalid)?;
        if element.element_type() != ElementType::EmbeddedDocument {
            continue;
        }
        if let RawBsonRef::Document(value) = element.value().map_err(invalid)? {
            match element.key_bytes() {
                b"$elemMatch" => query_documents(value, result, depth + 1)?,
                b"$not" => operator_documents(value, result, depth + 1)?,
                _ => {}
            }
        }
    }
    Ok(())
}

fn schema_documents(
    schema: &RawDocument,
    result: &mut HashSet<usize>,
    depth: usize,
) -> io::Result<()> {
    if depth > super::MAX_WIRE_DEPTH {
        return Ok(());
    }
    result.insert(schema.as_bytes().as_ptr() as usize);
    for element in schema.iter_elements() {
        let element = element.map_err(invalid)?;
        if !matches!(
            element.element_type(),
            ElementType::EmbeddedDocument | ElementType::Array
        ) {
            continue;
        }
        let value = element.value().map_err(invalid)?;
        match (element.key_bytes(), value) {
            (b"properties" | b"patternProperties" | b"dependencies", RawBsonRef::Document(map)) => {
                for property in map.iter_elements() {
                    let property = property.map_err(invalid)?;
                    if property.element_type() != ElementType::EmbeddedDocument {
                        continue;
                    }
                    if let RawBsonRef::Document(child) = property.value().map_err(invalid)? {
                        schema_documents(child, result, depth + 2)?;
                    }
                }
            }
            (
                b"items" | b"additionalItems" | b"additionalProperties" | b"not",
                RawBsonRef::Document(child),
            ) => {
                schema_documents(child, result, depth + 1)?;
            }
            (b"items" | b"allOf" | b"anyOf" | b"oneOf", RawBsonRef::Array(values)) => {
                for child in child_documents(values)? {
                    schema_documents(child, result, depth + 2)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "wire_schema_tests.rs"]
mod tests;
