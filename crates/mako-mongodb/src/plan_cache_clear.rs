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

pub(crate) struct Request<'a> {
    pub database: &'a str,
    pub collection: &'a str,
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document) -> Result<Self> {
        crate::command::validate_generic_fields(command)?;
        // BasicCommand ignores ordinary unknown options, but accepting these
        // would claim session, transaction or causal behavior we do not provide.
        for field in [
            "lsid",
            "txnNumber",
            "autocommit",
            "startTransaction",
            "stmtId",
            "stmtIds",
            "$clusterTime",
            "$configTime",
            "$topologyTime",
            "encryptionInformation",
        ] {
            if command.contains_key(field) {
                return Err(Error::unsupported(format!("{field} is not implemented")));
            }
        }
        if let Some(value) = command.get("maxTimeMS") {
            let count = crate::key::numeric_i64(value)?
                .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
            if !(0..=i64::from(i32::MAX)).contains(&count)
                || crate::compare::compare(value, &Bson::Int64(count))? != Ordering::Equal
            {
                return Err(Error::bad_value(
                    "maxTimeMS must be an integer in [0, 2147483647]",
                ));
            }
            if count != 0 {
                return Err(Error::unsupported("command deadlines are not implemented"));
            }
        }
        crate::index_catalog::local_read_concern(command, "planCacheClear")?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "planCacheClear does not support writeConcern",
            ));
        }
        let collection = match command.get("planCacheClear") {
            Some(Bson::String(name) | Bson::Symbol(name))
                if !name.is_empty() && !name.starts_with('.') && !name.contains('\0') =>
            {
                name
            }
            _ => {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    "invalid collection name",
                ))
            }
        };
        Ok(Self {
            database: command.get_str("$db").unwrap(),
            collection,
        })
    }
}

pub(crate) enum Selection {
    All,
    Shape(Key),
    // Nonidentifier sorts have no entries in the current cache.
    // Keeping this separate prevents accidentally clearing an unsorted shape.
    Uncached,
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
        if command.contains_key("collation") {
            if collation.is_empty() {
                return Err(Error::bad_value(
                    "optional field collation cannot be an empty object",
                ));
            }
            binary_collation(&collation)?;
        }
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
            Some(_) => return Ok(Self::Uncached),
        };
        Ok(Self::Shape(Key::new(
            &query,
            projection.cache_fields(),
            reverse,
            false,
        )?))
    }
}

fn object(command: &Document, field: &str) -> Result<Document> {
    match command.get(field) {
        None => Ok(Document::new()),
        Some(Bson::Document(value)) => Ok(value.clone()),
        Some(Bson::Array(values)) => Ok(values
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value.clone()))
            .collect()),
        _ => Err(Error::bad_value(format!("field {field} must be an object"))),
    }
}

fn type_error(field: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!("invalid type for collation.{field}"),
    )
}

fn binary_collation(document: &Document) -> Result<()> {
    let mut locale = None;
    for (field, value) in document {
        // IDL fields treat null and undefined as absent, except optionalBool.
        let absent = matches!(value, Bson::Null | Bson::Undefined);
        match field.as_str() {
            "locale" | "version" => {
                if absent {
                    continue;
                }
                let Bson::String(value) = value else {
                    return Err(type_error(field));
                };
                if field == "locale" {
                    locale = Some(value.as_str());
                }
            }
            "caseLevel" | "numericOrdering" | "normalization" => {
                if !absent && !matches!(value, Bson::Boolean(_)) {
                    return Err(type_error(field));
                }
            }
            "backwards" => {
                if !matches!(value, Bson::Boolean(_)) {
                    return Err(type_error(field));
                }
            }
            "strength" => {
                if absent {
                    continue;
                }
                let strength = crate::key::numeric_i32(value)?.ok_or_else(|| type_error(field))?;
                if !(0..=5).contains(&strength) {
                    return Err(Error::bad_value("collation strength must be in [0, 5]"));
                }
            }
            "caseFirst" | "alternate" | "maxVariable" => {
                if absent {
                    continue;
                }
                let Bson::String(value) = value else {
                    return Err(type_error(field));
                };
                let valid = match field.as_str() {
                    "caseFirst" => matches!(value.as_str(), "upper" | "lower" | "off"),
                    "alternate" => matches!(value.as_str(), "non-ignorable" | "shifted"),
                    _ => matches!(value.as_str(), "punct" | "space"),
                };
                if !valid {
                    return Err(Error::bad_value(format!("invalid collation.{field}")));
                }
            }
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("unknown collation field {field}"),
                ))
            }
        }
    }
    let locale =
        locale.ok_or_else(|| Error::new(40414, "IDLFailedToParse", "missing collation.locale"))?;
    if locale.is_empty() || locale.contains('\0') {
        return Err(Error::bad_value("invalid collation locale"));
    }
    if locale != "simple" {
        return Err(Error::unsupported(
            "nonbinary collations are not implemented",
        ));
    }
    Ok(())
}
