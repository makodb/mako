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
    let name = command
        .iter_elements()
        .next()
        .transpose()
        .map_err(invalid)?;
    let field = match name.map(|field| field.key_bytes()) {
        Some(b"create") => "validator",
        Some(b"find") => "filter",
        _ => return Ok(result),
    };
    if let Ok(query) = command.get_document(field) {
        query_documents(query, &mut result, 0)?;
    }
    Ok(result)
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
