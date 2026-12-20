//! Translate measurement index paths to their physical bucket components.
use bson::{Document, FieldName};

pub(crate) fn meta_path(meta: Option<&str>, key: &FieldName) -> Option<FieldName> {
    let tail = key.as_bytes().strip_prefix(meta?.as_bytes())?;
    (tail.is_empty() || tail.starts_with(b"."))
        .then(|| FieldName::from_bytes([b"meta".as_slice(), tail].concat()))
}

pub(crate) fn physical_key(meta: Option<&str>, logical: &Document) -> Document {
    let mut key = Document::new();
    for (name, order) in logical {
        if let Some(path) = meta_path(meta, name) {
            key.insert(path, order.clone());
            continue;
        }
        let path = |prefix: &[u8]| FieldName::from_bytes([prefix, name.as_bytes()].concat());
        if order.as_str() == Some("2dsphere") {
            key.insert(path(b"data."), "2dsphere_bucket");
            continue;
        }
        let mut bounds = [b"control.min.", b"control.max."];
        if crate::key::numeric_i32(order).ok().flatten() == Some(-1) {
            bounds.reverse();
        }
        for prefix in bounds {
            key.insert(path(prefix), order.clone());
        }
    }
    key
}

use super::Series;
use crate::{
    error::{Error, Result},
    index_command::Create,
    index_modify::invalid,
    index_spec::{specification_context, CommandSpec},
};
use bson::{doc, Bson};

pub(crate) fn first_batch(spec: &mut Document) {
    if let Some(version) = spec
        .get(crate::geo::index::VERSION)
        .and_then(crate::arithmetic::as_double)
    {
        spec.insert(crate::geo::index::VERSION, version as i32);
    }
    let mut ordered = Document::new();
    for key in [
        "v",
        "key",
        "name",
        "background",
        "unique",
        "hidden",
        "partialFilterExpression",
        "wildcardProjection",
        "sparse",
        "expireAfterSeconds",
        "collation",
        "2dsphereIndexVersion",
        "prepareUnique",
    ] {
        if let Some(v) = spec.remove(key) {
            ordered.insert(key, v);
        }
    }
    ordered.extend(std::mem::take(spec));
    *spec = ordered;
}

/// Metadata and measurement predicates can have the same top-level
/// logical operator. Both fields appear in BSON, even though a map-based
/// driver exposes just the last value.
pub(crate) fn physical_reply(spec: &mut Document) {
    if !spec.contains_key("originalSpec") {
        return;
    }
    let Ok(filter) = spec.get_document_mut("partialFilterExpression") else {
        return;
    };
    let Ok(parts) = filter.get_array("$and") else {
        return;
    };
    let [Bson::Document(meta), Bson::Document(data)] = parts.as_slice() else {
        return;
    };
    let Some(name) = meta.keys().next() else {
        return;
    };
    if meta.len() != 1
        || data.len() != 1
        || !matches!(name.as_str(), Some("$and" | "$or"))
        || !data.contains_key(name)
        || !is_meta_predicate(meta)
        || is_meta_predicate(data)
    {
        return;
    }
    *filter = Document::from_reply_fields(vec![
        (name.clone(), meta.get(name).unwrap().clone()),
        (name.clone(), data.get(name).unwrap().clone()),
    ]);
}

fn is_meta_predicate(doc: &Document) -> bool {
    doc.iter().all(|(name, v)| {
        name == "meta"
            || name.starts_with("meta.")
            || (matches!(name.as_str(), Some("$and" | "$or" | "$nor"))
                && v.as_array().is_some_and(|a| {
                    a.iter()
                        .all(|item| item.as_document().is_some_and(is_meta_predicate))
                }))
    })
}

fn bad_request(reason: Vec<u8>, request: &Document) -> Result<Error> {
    let mut message = b"BadValue: ".to_vec();
    message.extend(reason);
    message.extend_from_slice(b" Command request: ");
    crate::bson_diagnostic::document(&mut message, request)?;
    let (code, name) = if request.contains_key("dropIndexes") {
        (27, "IndexNotFound")
    } else {
        (67, "CannotCreateIndex")
    };
    Ok(Error::from_bytes(code, name, message))
}

impl Series {
    fn measurement(&self, field: &FieldName) -> bool {
        field != self.time.as_str() && meta_path(self.meta.as_deref(), field).is_none()
    }

    pub(crate) fn checked_key(
        &self,
        key: &Document,
        request: impl Fn() -> Document,
    ) -> Result<Document> {
        if key.is_empty() {
            return Err(bad_request(
                b"Empty object is not a valid index spec".to_vec(),
                &request(),
            )?);
        }
        for (field, kind) in key {
            if meta_path(self.meta.as_deref(), field).is_some() {
                continue;
            }
            if matches!(
                kind,
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
            ) {
                continue;
            }
            let time = field == self.time.as_str();
            if !time && kind.as_str() == Some("2dsphere") {
                continue;
            }
            let mut reason = b"Invalid index spec for time-series collection: ".to_vec();
            crate::bson_diagnostic::document(&mut reason, key)?;
            reason.extend_from_slice(if time{
                b". Indexes on the time field must be ascending or descending (numbers only): "
            }else{
                b". Indexes on measurement fields must be ascending or descending (numbers only), or '2dsphere': "
            });
            reason.extend_from_slice(field.as_bytes());
            reason.extend_from_slice(b": ");
            crate::bson_diagnostic::value(&mut reason, kind)?;
            return Err(bad_request(reason, &request())?);
        }
        Ok(physical_key(self.meta.as_deref(), key))
    }

    pub(crate) fn index_specs(&self, request: &Create) -> Result<Vec<CommandSpec>> {
        request
            .specs
            .iter()
            .map(|input| self.index_spec(request, input))
            .collect()
    }

    fn index_spec(&self, request: &Create, input: &Document) -> Result<CommandSpec> {
        if crate::text_search::catalog::is_text(input) {
            if request.strict {
                return Err(specification_context(
                    input,
                    Error::new(
                        323,
                        "APIStrictError",
                        "text indexes cannot be created with apiStrict: true",
                    ),
                ));
            }
            return Err(invalid(
                "Text indexes are not supported on time-series collections",
            ));
        }
        if input.get_bool("unique") == Ok(true)
            || input.get("unique").is_some_and(|v| {
                matches!(
                    v,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) && crate::compare::compare(v, &Bson::Int32(0)).is_ok_and(|n| !n.is_eq())
            })
        {
            return Err(invalid(
                "Unique indexes are not supported on time-series collections",
            ));
        }
        let mut spec = input.clone();
        let key = match spec.remove("key") {
            Some(Bson::Document(key)) => key,
            None => Document::new(),
            _ => {
                return Err(Error::new(
                    10065,
                    "Location10065",
                    "invalid parameter: expected an object (key)",
                ))
            }
        };
        let measures = key.keys().any(|field| self.measurement(field));
        let mut physical = if input.contains_key("key") {
            self.checked_key(&key,||doc!{"createIndexes":&request.collection,"v":2,"indexes":request.specs.clone(),"ignoreUnknownIndexOptions":false})?
        } else {
            Document::new()
        };
        let mut meta_only = false;
        if let Some(filter) = input.get("partialFilterExpression") {
            if input.contains_key("collation") {
                return Err(Error::new(85, "IndexOptionsConflict",
                    "On a time-series collection, partialFilterExpression and collation arguments are incompatible"));
            }
            let array;
            let predicate = match filter {
                Bson::Document(d) => d,
                Bson::Array(elements) => {
                    array = elements
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v.clone()))
                        .collect::<Document>();
                    &array
                }
                _ => {
                    return Err(Error::new(
                        10065,
                        "Location10065",
                        "invalid parameter: expected an object (partialFilterExpression)",
                    ))
                }
            };
            let mut query = crate::query::Query::parse_partial(predicate)?;
            query.optimize()?;
            let filters = super::filter::Filter {
                time: &self.time,
                meta: self.meta.as_deref(),
                span_ms: self.span_ms(),
                same_locale: true,
            };
            let matcher = query.serialize_matcher()?;
            meta_only = !matcher.is_empty() && filters.metadata(&matcher).is_some();
            spec.insert("partialFilterExpression", filters.translate(&matcher)?);
            if filter.as_array().is_some() {
                spec.insert("key", physical);
                spec.insert("originalSpec", input.clone());
                return Err(specification_context(
                    &spec,
                    Error::new(
                        14,
                        "TypeMismatch",
                        "The field 'partialFilterExpression' must be an object, but got array",
                    ),
                ));
            }
        }
        if input.contains_key("expireAfterSeconds") {
            if !meta_only {
                return Err(invalid("TTL indexes on time-series collections require a partialFilterExpression on the metaField"));
            }
            if key.len() != 1 {
                let mut message=b"TTL indexes are single-field indexes, compound indexes do not support TTL. Index spec: ".to_vec();
                crate::bson_diagnostic::document(&mut message, &key)?;
                return Err(Error::from_bytes(67, "CannotCreateIndex", message));
            }
            let Some(order) = key.get(&self.time) else {
                return Err(invalid(
                    "TTL indexes on non-time fields are not supported on time-series collections",
                ));
            };
            physical.clear();
            physical.insert(format!("control.min.{}", self.time), order.clone());
        }
        if measures && input.contains_key("sparse") {
            return Err(invalid(
                "Sparse indexes are not supported on time-series measurements",
            ));
        }
        spec.insert("key", physical);
        let logical = (measures || input.contains_key("partialFilterExpression")).then_some(input);
        CommandSpec::bucket(spec, logical)
    }
}
