//! Command parsing for clearing classic plan choices. Shape validation happens
//! only after the caller establishes that the target collection exists.
use crate::error::{Error, Result};
use crate::{
    expression::Context, plan_cache::Key, projection::Projection, query::Query, sort::Sort,
};
use bson::{Bson, Document};
use std::cmp::Ordering;

pub(crate) fn help_requested(command: &Document) -> Result<bool> {
    crate::index_catalog::validate_read_concern_type(command)?;
    match command.get("help") {
        None | Some(Bson::Null | Bson::Undefined) => Ok(false),
        Some(Bson::Boolean(value)) => Ok(*value),
        Some(value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_))) => {
            Ok(crate::compare::compare(value, &Bson::Int32(0))? != Ordering::Equal)
        }
        _ => Err(Error::new(
            14,
            "TypeMismatch",
            "help must be boolean or numeric",
        )),
    }
}

// BasicCommand constructs its namespace after session validation, before help
// and run-time options. Empty collection names are rejected later by run().
pub(crate) fn validate_namespace_prefix(command: &Document) -> Result<()> {
    let database = command
        .get("$db")
        .and_then(Bson::as_string_bytes)
        .expect("generic metadata parser validated the database");
    crate::request_metadata::validate_database(database)?;
    let collection = match command.values().next() {
        Some(Bson::String(value) | Bson::Symbol(value)) => value.as_bytes(),
        Some(Bson::RawString(value)) => value.as_slice(),
        _ => return Ok(()),
    };
    if collection.starts_with(b".") {
        let mut message = b"Collection names cannot start with '.': ".to_vec();
        message.extend_from_slice(collection);
        return Err(Error::from_bytes(73, "InvalidNamespace", message));
    }
    if collection.contains(&0) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    Ok(())
}

pub(crate) struct Request<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub deadline: Option<std::time::Instant>,
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document, raw: Option<&[u8]>) -> Result<Self> {
        // Generic metadata, routing and session attachment precede this parser.
        crate::command::validate_database_field(command)?;
        let deadline = crate::read_metadata::deadline(command)?;
        let name = command
            .keys()
            .next()
            .and_then(|name| name.as_str())
            .unwrap();
        crate::read_metadata::local_concern(command, name, raw)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        let collection = match command.get(name) {
            Some(Bson::String(name) | Bson::Symbol(name))
                if !name.is_empty() && !name.starts_with('.') && !name.contains('\0') =>
            {
                name
            }
            Some(Bson::Binary(value)) if value.subtype == bson::spec::BinarySubtype::Uuid => {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "Collection name must be provided. UUID is not valid in this context",
                ))
            }
            Some(value) if !matches!(value, Bson::String(_) | Bson::Symbol(_)) => {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "collection name has invalid type {}",
                        crate::command::bson_type_name(value)
                    ),
                ))
            }
            _ => {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "Invalid namespace specified '{}'",
                        command.get_str("$db").unwrap()
                    ),
                ))
            }
        };
        Ok(Self {
            database: command.get_str("$db").unwrap(),
            collection,
            deadline,
        })
    }
}

pub(crate) enum Selection {
    All,
    Shape(Key),
}

impl Selection {
    pub fn parse(command: &Document, context: &Context) -> Result<Self> {
        if !command.contains_key("query") {
            if ["sort", "projection", "collation"]
                .iter()
                .any(|field| command.contains_key(*field))
            {
                return Err(Error::bad_value(
                    "sort, projection, or collation provided without query",
                ));
            }
            return Ok(Self::All);
        }
        // Validate all outer object types before parsing any of their contents.
        let filter = object(command, "query")?;
        let sort_spec = object(command, "sort")?;
        let projection_spec = object(command, "projection")?;
        let collation = object(command, "collation")?;
        if command.contains_key("collation") && collation.is_empty() {
            return Err(Error::bad_value(
                "optional field collation cannot be an empty object",
            ));
        }
        let _ordering = crate::collation::Collation::for_read(Some(&collation))
            .map_err(|e| e.with_context("unable to parse collation"))?
            .enter();
        let mut query = Query::parse_unoptimized(&filter, context)?;
        let mut projection = Projection::parse_unoptimized(&projection_spec, context)?;
        if projection.needs_position() && query.uses_expression() {
            return Err(Error::new(
                224,
                "QueryFeatureNotAllowed",
                "$expr is not allowed with positional projection",
            ));
        }
        let sort = Sort::parse(&sort_spec)?;
        query.optimize()?;
        projection.optimize()?;
        let reverse = match sort {
            None => None,
            // Canonicalization moves $natural to a hint. Hints are excluded
            // from the clear-command shape, so both directions clear unsorted.
            Some(sort) if sort.natural_reverse.is_some() => None,
            Some(sort) if sort.sorts_identifier() => Some(!sort.fields[0].1),
            Some(sort) => {
                return Ok(Self::Shape(Key::sorted(
                    &query,
                    projection.cache_fields(),
                    &sort,
                    false,
                )?))
            }
        };
        Ok(Self::Shape(Key::new(
            &query,
            projection.cache_fields(),
            reverse,
            false,
        )?))
    }
}

pub(crate) fn object(command: &Document, field: &str) -> Result<Document> {
    match command.get(field) {
        None => Ok(Document::new()),
        Some(Bson::Document(value)) => Ok(value.clone()),
        Some(Bson::Array(values)) => Ok(values
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value.clone()))
            .collect()),
        _ => Err(Error::bad_value(format!(
            "{}field {field} must be an object",
            if field == "query" {
                "required "
            } else {
                "optional "
            }
        ))),
    }
}
