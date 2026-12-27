//! Translate measurement predicates into conservative tests on buckets.
//! A read keeps the original match after unpacking. Partial indexes store
//! the physical predicate and remember the unmodified logical definition.
use super::index::meta_path;
use crate::error::{Error, Result};
use crate::query::Query;
use bson::{doc, Bson, DateTime, Document, FieldName};

pub(super) struct Filter<'a> {
    pub time: &'a str,
    pub meta: Option<&'a str>,
    pub span_ms: i64,
    pub same_locale: bool,
}

fn reject(reason: &str, predicate: &Document) -> Error {
    let mut text = format!(
        "Error translating non-metadata time-series predicate to operate on buckets: {reason}: "
    )
    .into_bytes();
    if let Err(error) = crate::bson_diagnostic::document(&mut text, predicate) {
        return error;
    }
    Error::from_bytes(5916301, "Location5916301", text)
}

fn join(mut parts: Vec<Document>) -> Document {
    match parts.len() {
        0 => Document::new(),
        1 => parts.pop().unwrap(),
        _ => doc! {"$and":parts},
    }
}

impl Filter<'_> {
    // Keep necessary conditions. Drop an unsupported conjunct, but retain
    // all branches of a disjunction or omit it entirely. Build geographic
    // nodes directly so the internal operator stays out of the public parser.
    pub(super) fn candidate(&self, input: &Document) -> Option<Query> {
        self.read_candidate(input, false)
    }

    pub(super) fn read_candidate(&self, input: &Document, bounded: bool) -> Option<Query> {
        if bounded {
            if let Ok(time) = input.get_document(self.time) {
                if let Some(query) = self.bounded_time(time) {
                    return Query::parse_partial(&query).ok();
                }
            }
        }
        if let Ok(terms) = input.get_array("$and") {
            return terms
                .iter()
                .filter_map(Bson::as_document)
                .filter_map(|part| self.read_candidate(part, bounded))
                .reduce(Query::and);
        }
        if let Ok(terms) = input.get_array("$or") {
            let children = terms
                .iter()
                .map(|v| self.read_candidate(v.as_document()?, bounded))
                .collect::<Option<Vec<_>>>()?;
            return Some(Query::any_of(children));
        }
        if let Ok(spec) = input.get_document("$jsonSchema") {
            if let Ok(required) = spec.get_array("required") {
                return required
                    .iter()
                    .filter_map(Bson::as_string_bytes)
                    .filter(|key| !key.contains(&b'.') && !key.starts_with(b"$") && !key.is_empty())
                    .filter_map(|key| self.candidate(&doc! {FieldName::from(key):{"$exists":true}}))
                    .reduce(Query::and);
            }
        }
        let (field, predicate) = input.iter().next()?;
        if !field.starts_with("$") && meta_path(self.meta, field).is_none() {
            if let Some((op, region)) = predicate.as_document().and_then(|d| d.iter().next()) {
                if let Some(op @ ("$geoWithin" | "$within" | "$geoIntersects")) = op.as_str() {
                    return Query::bucket_region(field, op, region.as_document()?).ok();
                }
            }
        }
        Query::parse_partial(&self.translate(input).ok()?).ok()
    }

    // For a fresh series the first four ObjectId bytes are the unsigned
    // seconds of the rounded bucket start. Only use that layout while the
    // catalog guarantees it. Extended dates wrap in those same four bytes.
    fn bounded_time(&self, predicate: &Document) -> Option<Document> {
        let (op, operand) = predicate.iter().next()?;
        if op == "$in" {
            let branches = operand
                .as_array()?
                .iter()
                .map(|v| self.bounded_time(&doc! {"$eq":v}))
                .collect::<Option<Vec<_>>>()?;
            return Some(match branches.len() {
                0 => doc! {"$alwaysFalse":1},
                1 => branches.into_iter().next()?,
                _ => doc! {"$or":branches},
            });
        }
        let date = operand.as_datetime()?.timestamp_millis();
        let op = op.as_str()?;
        let lower = matches!(op, "$gt" | "$gte" | "$eq");
        let upper = matches!(op, "$lt" | "$lte" | "$eq");
        if !lower && !upper {
            return None;
        }
        let end = i64::from(u32::MAX) * 1000;
        if date < 0 || date > end {
            let impossible = if date < 0 { upper } else { lower };
            return Some(if impossible {
                doc! {"$alwaysFalse":1}
            } else {
                Document::new()
            });
        }
        let oid = |seconds: i64, high: bool| {
            let mut bytes = if high { [0xff; 12] } else { [0; 12] };
            bytes[..4].copy_from_slice(&(seconds as u32).to_be_bytes());
            bson::oid::ObjectId::from_bytes(bytes)
        };
        let min = format!("control.min.{}", self.time);
        let max = format!("control.max.{}", self.time);
        let mut parts = Vec::new();
        if lower {
            let strict = op == "$gt";
            let start = date - self.span_ms;
            let cmp = if strict {
                "$_internalExprGt"
            } else {
                "$_internalExprGte"
            };
            let bound = oid(start.max(0) / 1000, strict && start >= 0);
            parts.push(doc! {"_id":{(if strict {"$gt"} else {"$gte"}):bound}});
            parts.push(doc! {max.clone():{cmp:operand}});
            if start >= 0 {
                parts.push(doc! {min.clone():{cmp:DateTime::from_millis(start)}});
            }
        }
        if upper {
            let strict = op == "$lt";
            let stop = date + self.span_ms;
            let cmp = if strict {
                "$_internalExprLt"
            } else {
                "$_internalExprLte"
            };
            let bound = oid((date + 999) / 1000, !strict);
            parts.push(doc! {"_id":{(if strict {"$lt"} else {"$lte"}):bound}});
            parts.push(doc! {min:{cmp:operand}});
            if stop <= end {
                parts.push(doc! {max:{cmp:DateTime::from_millis(stop)}});
            }
        }
        Some(join(parts))
    }

    // Sufficient conditions have the opposite composition rule from
    // candidates. One true disjunct suffices, every conjunct must hold.
    pub(super) fn whole(&self, input: &Document) -> Option<Document> {
        if let Ok(terms) = input.get_array("$and") {
            let clauses = terms
                .iter()
                .map(|v| self.whole(v.as_document()?))
                .collect::<Option<Vec<_>>>()?;
            return Some(join(clauses));
        }
        if let Ok(terms) = input.get_array("$or") {
            let mut clauses = terms
                .iter()
                .filter_map(|v| self.whole(v.as_document()?))
                .collect::<Vec<_>>();
            return match clauses.len() {
                0 => None,
                1 => clauses.pop(),
                _ => Some(doc! {"$or":clauses}),
            };
        }
        if let Some(meta) = self.metadata(input) {
            return Some(meta);
        }
        let condition = input.get_document(self.time).ok()?;
        let (op, v) = condition.iter().next()?;
        v.as_datetime()?;
        let min = format!("control.min.{}", self.time);
        let max = format!("control.max.{}", self.time);
        match op.as_str()? {
            "$eq" => Some(doc! {"$and":[{min:condition},{max:condition}]}),
            "$gt" | "$gte" => Some(doc! {min:condition}),
            "$lt" | "$lte" => Some(doc! {max:condition}),
            _ => None,
        }
    }

    pub(super) fn metadata(&self, input: &Document) -> Option<Document> {
        let mut result = Document::new();
        for (name, condition) in input {
            if matches!(name.as_str(), Some("$and" | "$or" | "$nor")) {
                let children = condition
                    .as_array()?
                    .iter()
                    .map(|d| self.metadata(d.as_document()?).map(Bson::Document))
                    .collect::<Option<Vec<_>>>()?;
                result.insert(name, children);
            } else {
                result.insert(meta_path(self.meta, name)?, condition.clone());
            }
        }
        Some(result)
    }

    pub(super) fn translate(&self, expression: &Document) -> Result<Document> {
        if let Some(meta) = self.metadata(expression) {
            return Ok(meta);
        }
        let mut meta = Vec::new();
        let mut rest = Vec::new();
        if let Ok(parts) = expression.get_array("$and") {
            for part in parts {
                let sub = part.as_document().expect("serialized predicate");
                if let Some(condition) = self.metadata(sub) {
                    meta.push(condition);
                } else {
                    rest.push(self.translate_node(sub)?);
                }
            }
        } else {
            return self.translate_node(expression);
        }
        let mut result = join(meta);
        let other = join(rest);
        // MongoDB can emit two $and fields. Persist one unambiguous tree.
        // Reconstruct both fields only when returning a catalog descriptor.
        if result.keys().any(|k| other.contains_key(k)) {
            return Ok(doc! {"$and":[result,other]});
        }
        result.extend(other);
        Ok(result)
    }

    fn translate_node(&self, node: &Document) -> Result<Document> {
        let unsupported = || reject("can't handle this predicate", node);
        let Some((key, predicate)) = node.iter().next() else {
            return Ok(Document::new());
        };
        if node.len() != 1 {
            return Err(unsupported());
        }
        if let Some(path) = meta_path(self.meta, key) {
            return Ok(doc! {path:predicate.clone()});
        }
        if key == "$and" || key == "$or" {
            let mut parts = Vec::new();
            for part in predicate.as_array().ok_or_else(unsupported)? {
                parts.push(self.translate_node(part.as_document().ok_or_else(unsupported)?)?);
            }
            return Ok(doc! {key.clone():parts});
        }
        if key.starts_with("$") {
            return Err(unsupported());
        }
        let condition = predicate.as_document().ok_or_else(unsupported)?;
        let (op, value) = condition.iter().next().ok_or_else(unsupported)?;
        let name = op.as_str().ok_or_else(unsupported)?;
        if name == "$in" {
            let values = value.as_array().ok_or_else(unsupported)?;
            if values.is_empty() {
                return Ok(doc! {"$alwaysFalse":1});
            }
            let mut parts = Vec::with_capacity(values.len());
            for value in values {
                if value == &Bson::Null {
                    return Err(reject(
                        "can't handle {$eq: null} predicate (inside $in predicate)",
                        node,
                    ));
                }
                if crate::legacy_value::is_regex(value) {
                    return Err(reject(
                        "can't handle $regex predicate (inside $in predicate)",
                        node,
                    ));
                }
                if matches!(value, Bson::Array(_) | Bson::Document(_)) {
                    return Err(reject(
                        "operand can't be an object or array",
                        &doc! {key.clone():{"$eq":value.clone()}},
                    ));
                }
                parts.push(self.comparison(key, "$eq", value, node)?);
            }
            return Ok(doc! {"$or":parts});
        }
        self.comparison(key, name, value, node)
    }

    fn comparison(
        &self,
        field: &FieldName,
        op: &str,
        value: &Bson,
        node: &Document,
    ) -> Result<Document> {
        let endpoint = |prefix: &[u8]| FieldName::from_bytes([prefix, field.as_bytes()].concat());
        let min = endpoint(b"control.min.");
        let max = endpoint(b"control.max.");
        if op == "$exists" && value.as_bool() == Some(true) {
            return Ok(doc! {"$and":[{min:{"$exists":true}},{max:{"$exists":true}}]});
        }
        let suffix = match op {
            "$lt" => "Lt",
            "$lte" => "Lte",
            "$gt" => "Gt",
            "$gte" => "Gte",
            "$eq" => "Eq",
            _ => return Err(reject("can't handle this predicate", node)),
        };
        match value {
            Bson::Null => return Err(reject("can't handle comparison to null", node)),
            Bson::Document(_) | Bson::Array(_) => {
                return Err(reject("operand can't be an object or array", node))
            }
            Bson::RegularExpression(_) | Bson::Undefined => {
                return Err(reject("can't handle this predicate", node))
            }
            _ if crate::compare::rank(value) == 15 && !self.same_locale => {
                return Err(reject(
                    "collation on the query does not match the collection default",
                    node,
                ))
            }
            _ => {}
        }
        let mut parts = Vec::new();
        let mut add = |path: &FieldName, kind: &str, operand: Bson| {
            parts.push(doc! {path.clone():{format!("$_internalExpr{kind}"):operand}});
        };
        let offset = |before: bool| -> Result<Bson> {
            let Bson::DateTime(date) = value else {
                return Err(reject(
                    "can't handle comparison of time field to a non-Date type",
                    node,
                ));
            };
            let millis = date.timestamp_millis();
            Ok(Bson::DateTime(DateTime::from_millis(if before {
                millis.saturating_sub(self.span_ms)
            } else {
                millis.saturating_add(self.span_ms)
            })))
        };
        let time = field == self.time;
        match op {
            "$eq" => {
                add(&min, "Lte", value.clone());
                if time {
                    add(&min, "Gte", offset(true)?);
                }
                add(&max, "Gte", value.clone());
                if time {
                    add(&max, "Lte", offset(false)?);
                }
            }
            "$gt" | "$gte" => {
                add(&max, suffix, value.clone());
                if time {
                    add(&min, suffix, offset(true)?);
                }
            }
            _ => {
                add(&min, suffix, value.clone());
                if time {
                    add(&max, suffix, offset(false)?);
                }
            }
        }
        Ok(join(parts))
    }
}
