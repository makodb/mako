//! The distinct command returns a bounded BSON set, with index projections
//! retaining the distinction between missing, null and undefined values.
use crate::{
    error::{Error, Result},
    hint::Hint,
    index_catalog::Target,
    query::Query,
};
use bson::{spec::BinarySubtype, Bson, Document, Uuid};
use std::time::{Duration, Instant};

mod explain;
#[path = "distinct_scan.rs"]
mod scan;
pub(crate) mod seek;
#[path = "distinct_values.rs"]
mod values;
pub(crate) use values::values_at_path;

#[path = "distinct_view.rs"]
mod view;

pub(crate) fn target(command: &Document) -> Result<Target> {
    if let Some(value) = command.get("maxTimeMS") {
        max_time(value)?;
    }
    if command.contains_key("writeConcern") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Command does not support writeConcern",
        ));
    }
    crate::command::validate_database_field(command)?;
    let value = command.get("distinct").expect("command name");
    match value {
        Bson::String(name) | Bson::Symbol(name) => {
            let database = command.get_str("$db").unwrap_or("");
            let message = if name.is_empty() {
                Some(format!("Invalid namespace specified '{database}'"))
            } else if name.starts_with('.') {
                Some(format!("Collection names cannot start with '.': {name}"))
            } else if name.contains(['$', '\0']) {
                Some(format!(
                    "Invalid collection name specified '{database}.{name}'"
                ))
            } else {
                None
            };
            if let Some(message) = message {
                return Err(Error::new(73, "InvalidNamespace", message));
            }
            Ok(Target::Name(name.clone()))
        }
        Bson::Binary(value) if value.subtype == BinarySubtype::Uuid => {
            let bytes = value.bytes.as_slice().try_into().map_err(|_| {
                Error::new(207, "InvalidUUID", "collection UUID must contain 16 bytes")
            })?;
            Ok(Target::Uuid(Uuid::from_bytes(bytes)))
        }
        _ => Err(Error::new(
            73,
            "InvalidNamespace",
            format!("collection name has invalid type {}", type_name(value)),
        )),
    }
}

pub(crate) fn help_requested(command: &Document) -> Result<bool> {
    match command.get("help") {
        None | Some(Bson::Null | Bson::Undefined) => Ok(false),
        Some(Bson::Boolean(value)) => Ok(*value),
        Some(value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_))) =>
            Ok(crate::compare::compare(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal),
        Some(value) => Err(Error::new(14, "TypeMismatch", format!("BSON field 'request.help' is the wrong type '{}', expected types '[long, double, decimal, bool, int']", type_name(value)))),
    }
}

pub(crate) struct Request<'a> {
    ordering: crate::collation::Collation,
    key: &'a [u8],
    path: Vec<bson::FieldName>,
    query: Query,
    empty_query: bool,
    hint: Hint,
    collation: Option<&'a Document>,
    deadline: Option<Instant>,
}

fn type_name(value: &Bson) -> &'static str {
    crate::command::bson_type_name(value)
}

fn wrong_type(field: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{field}' is the wrong type '{}', expected type '{expected}'",
            type_name(value)
        ),
    )
}

fn object<'a>(
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
    value: &'a Bson,
) -> Result<Option<&'a Document>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::Document(value) => Ok(Some(value)),
        value => Err(wrong_type(
            &format!("distinctCommandRequest.{field}"),
            value,
            "object",
        )),
    }
}

impl<'a> Request<'a> {
    pub(crate) fn distributed(
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
        namespace: (&str, &str),
        command: &'a Document,
        context: &crate::expression::Context,
        raw: Option<&[u8]>,
    ) -> Result<Option<Vec<Bson>>> {
        let empty = Document::new();
        let filter = command.get_document("query").unwrap_or(&empty);
        let gathered = crate::router::peer::gather(
            store,
            worker,
            namespace,
            filter,
            false,
            || {
                let request = Self::parse(command, context, raw)?;
                if request.hint.explicit() || request.requires_text_index() {
                    return Err(Error::unsupported(
                        "Distributed distinct requires an ordinary predicate",
                    ));
                }
                Ok((request, values::Values::default()))
            },
            |(request, values), doc, _| {
                let _scope = request.ordering.enter();
                if request.query.matches(&doc)? {
                    values.document(&doc, &request.path)?;
                }
                Ok(())
            },
        )?;
        gathered.map(|rows| rows.output.1.finish()).transpose()
    }

    pub fn parse(
        command: &'a Document,
        context: &crate::expression::Context,
        raw: Option<&[u8]>,
    ) -> Result<Self> {
        Self::parse_options(command, context, raw, true)
    }

    pub(crate) fn parse_options(
        command: &'a Document,
        context: &crate::expression::Context,
        raw: Option<&[u8]>,
        plan_scan: bool,
    ) -> Result<Self> {
        let mut key = None;
        let mut query = None;
        let mut collation = None;
        let mut hint = Hint::None;
        let mut deadline = None;
        for (field, value) in command {
            if crate::command::validate_field_name(
                field,
                &[
                    "distinct",
                    "key",
                    "query",
                    "collation",
                    "hint",
                    "querySettings",
                    "mirrored",
                    "readConcern",
                    "writeConcern",
                    "maxTimeMS",
                    "$queryOptions",
                    "help",
                    "sampleId",
                    "encryptionInformation",
                ],
            )
            .is_err()
            {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field 'distinctCommandRequest.{field}' is an unknown field."),
                ));
            }
            match field.as_str() {
                Some("key") => match value {
                    Bson::Null | Bson::Undefined => (),
                    value if value.as_string_bytes().is_some() => key = value.as_string_bytes(),
                    _ => return Err(wrong_type("distinctCommandRequest.key", value, "string")),
                },
                Some("query") => query = object(field, value)?,
                Some("collation") => collation = object(field, value)?,
                Some("hint") => {
                    hint = Hint::parse(Some(value)).map_err(|_| {
                        Error::new(9, "FailedToParse", "Hint must be a string or an object")
                    })?
                }
                Some("mirrored") if !matches!(value, Bson::Boolean(_)) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Field 'mirrored' should be a boolean value, but found: {}",
                            type_name(value)
                        ),
                    ));
                }
                Some("maxTimeMS") => {
                    let millis = max_time(value)?;
                    if millis != 0 {
                        deadline = Some(Instant::now() + Duration::from_millis(millis));
                    }
                }
                Some("$queryOptions") if !matches!(value, Bson::Document(_)) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "\"$queryOptions\" had the wrong type. Expected object, found {}",
                            type_name(value)
                        ),
                    ));
                }
                Some("sampleId") | Some("encryptionInformation") => {
                    return Err(Error::unsupported(format!("{field} is not implemented")))
                }
                _ => (),
            }
        }
        let key = key.ok_or_else(|| {
            Error::new(
                40414,
                "IDLFailedToParse",
                "BSON field 'distinctCommandRequest.key' is missing but a required field",
            )
        })?;
        if command
            .get("querySettings")
            .is_some_and(|value| !matches!(value, Bson::Null | Bson::Undefined))
        {
            return Err(Error::new(
                7923000,
                "Location7923000",
                "BSON field 'querySettings' is an unknown field",
            ));
        }
        if key.contains(&0) {
            return Err(Error::new(
                31032,
                "Location31032",
                "Key field cannot contain an embedded null byte",
            ));
        }
        let collation = collation.filter(|spec| !spec.is_empty());
        if let Some(spec) = collation {
            for field in ["locale", "version"] {
                if let Some(value) = spec.get(field) {
                    if !matches!(value, Bson::Null | Bson::Undefined | Bson::String(_)) {
                        return Err(wrong_type(&format!("collation.{field}"), value, "string"));
                    }
                }
            }
        }
        let ordering = crate::collation::current().resolve(collation)?;
        let _collation = ordering.enter();
        let empty = Document::new();
        let query_doc = query.unwrap_or(&empty);
        let mut query = Query::parse_with_context(query_doc, context, false)?;
        if crate::read_metadata::distinct_concern_is_null(command, raw)? {
            crate::read_metadata::collection_concern(command, "distinct", raw)?;
        }
        let path = path(key)?;
        // An explain on an absent namespace stops at EOF after parsing
        // the hint shape. No scan direction is selected in that case.
        if plan_scan {
            let natural = hint.natural_direction()?;
            if query.uses_expression() && !hint.secondary() {
                let bounded = natural.is_none() && query.identifier_bounds()?.is_some();
                query.prepare_expression_constants(bounded);
            }
        }
        Ok(Self {
            ordering,
            key,
            path,
            query,
            empty_query: query_doc.is_empty(),
            hint,
            collation,
            deadline,
        })
    }

    fn check_deadline(&self) -> Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(Error::new(
                50,
                "MaxTimeMSExpired",
                "operation exceeded time limit",
            ));
        }
        Ok(())
    }

    fn plan_error(
        &self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        error: Error,
        database: &str,
        collection: &str,
    ) -> Error {
        error.with_plan_context(|attempted| {
            crate::query::PlanContext {
                collation: self.collation,
                ..crate::query::PlanContext::new(database, collection, &self.query)
            }
            .format_indexed(tx, attempted)
        })
    }
}

fn path(key: impl AsRef<[u8]>) -> Result<Vec<bson::FieldName>> {
    crate::expression::field_path(key)
}

fn max_time(value: &Bson) -> Result<u64> {
    let count = crate::key::numeric_i64(value)?
        .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
    if count < 0 || count > i64::from(i32::MAX) {
        return Err(Error::bad_value(format!(
            "{count} value for maxTimeMS is out of range [0, 2147483647]"
        )));
    }
    if matches!(value, Bson::Double(_)) && crate::key::numeric_integer(value)? != Some(count) {
        return Err(Error::bad_value("maxTimeMS has non-integral value"));
    }
    Ok(count as u64)
}
