//! Find-and-modify keeps selection and mutation atomic. Projection execution
//! follows the committed write, so a projection failure does not undo it.
use crate::{
    error::{Error, Result},
    hint::Hint,
    projection::Projection,
    query::Query,
    sort::Sort,
    storage::Store,
    update::Update,
};
use bson::{doc, spec::BinarySubtype, Bson, Document};
use std::time::{Duration, Instant};

#[path = "find_modify_explain.rs"]
pub(crate) mod explain;
#[path = "find_modify_scan.rs"]
mod scan;
#[path = "find_modify_timeseries.rs"]
mod timeseries;

pub(crate) fn help() -> Document {
    doc! { "help": concat!(
    "help for: findAndModify { findAndModify: \"collection\", query: {processed:false}, update: {$set: {processed:true}}, new: true}\n",
    "{ findAndModify: \"collection\", query: {processed:false}, remove: true, sort: {priority:-1}}\n",
    "Either update or remove is required, all other fields have default values.\n",
    "Output is in the \"value\" field\n"), "ok": 1.0 }
}

pub(crate) struct Request<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub upsert: bool,
    remove: bool,
    new: bool,
    query: Option<&'a Document>,
    update: Option<&'a Bson>,
    fields: Option<&'a Document>,
    sort: Option<&'a Document>,
    variables: Option<&'a Document>,
    collation: Option<&'a Document>,
    array_filters: Option<&'a [Bson]>,
    hint: Hint,
    strict: bool,
    bypass_timestamps: bool,
    bypass_validation: bool,
    pub deadline: Option<Instant>,
}

pub(crate) struct Prepared<'a> {
    request: Request<'a>,
    ordering: crate::collation::Collation,
    query: Query,
    update: Option<Update>,
    projection: Option<Projection>,
    context: crate::expression::Context,
    sort: Option<Sort>,
    selection_indexes: Vec<[u8; 12]>,
    selected_text_score: Option<f64>,
}

pub(crate) struct Applied {
    pub image: Option<Document>,
    pub matched: bool,
    pub inserted: Option<Bson>,
    pub modified: bool,
}

/// Already-validated write fields share the atomic selector with findAndModify.
/// Bulk requests validate their complete envelope before preparing any write.
#[derive(Clone, Copy)]
pub(crate) struct Write<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub query: &'a Document,
    pub update: Option<&'a Bson>,
    pub array_filters: Option<&'a [Bson]>,
    pub sort: Option<&'a Document>,
    pub hint: Option<&'a Bson>,
    pub variables: Option<&'a Document>,
    pub constants: Option<&'a Document>,
    pub collation: Option<&'a Document>,
    pub multi: bool,
    pub upsert: bool,
    pub strict: bool,
    pub bypass_timestamps: bool,
    pub bypass_validation: bool,
    pub deadline: Option<Instant>,
}

impl<'a> Write<'a> {
    pub fn prepare(
        self,
        store: &Store,
        context: &crate::expression::Context,
    ) -> Result<Prepared<'a>> {
        self.request()?.prepare_in_context(
            store.update_clock(),
            context.clone(),
            self.constants,
            self.multi,
        )
    }

    pub(crate) fn request(&self) -> Result<Request<'a>> {
        Ok(Request {
            database: self.database,
            collection: self.collection,
            upsert: self.upsert,
            remove: self.update.is_none(),
            new: false,
            query: Some(self.query),
            update: self.update,
            fields: None,
            sort: self.sort,
            variables: self.variables,
            collation: self.collation,
            array_filters: self.array_filters,
            hint: Hint::parse(self.hint)?,
            strict: self.strict,
            bypass_timestamps: self.bypass_timestamps,
            bypass_validation: self.bypass_validation,
            deadline: self.deadline,
        })
    }
}

use crate::command::bson_type_name as type_name;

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

fn object<'a>(field: &str, value: &'a Bson) -> Result<Option<&'a Document>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::Document(value) => Ok(Some(value)),
        value => Err(wrong_type(field, value, "object")),
    }
}

fn flag(field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized), value: &Bson) -> Result<bool> {
    match value {
        Bson::Null | Bson::Undefined => Ok(false),
        Bson::Boolean(value) => Ok(*value),
        value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)) =>
            Ok(crate::compare::compare(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal),
        value => Err(Error::new(14, "TypeMismatch", format!("BSON field 'findAndModify.{field}' is the wrong type '{}', expected types '[bool, long, double, int, decimal']", type_name(value)))),
    }
}

fn parse_error(message: &str) -> Error {
    Error::new(9, "FailedToParse", message)
}

impl<'a> Request<'a> {
    pub fn parse(command: &'a Document) -> Result<Self> {
        Self::parse_request(command, true)
    }

    pub fn parse_explain(command: &'a Document) -> Result<Self> {
        // Explain checks database presence before parsing update stages.
        Self::parse_request(command, false)
    }

    fn parse_request(command: &'a Document, validate_pipeline: bool) -> Result<Self> {
        let mut deadline = None;
        if let Some(value) = command.get("maxTimeMS") {
            let count = crate::key::numeric_i64(value)?
                .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
            if count < 0 || count > i64::from(i32::MAX) {
                return Err(Error::bad_value(format!(
                    "{count} value for maxTimeMS is out of range [0, 2147483647]"
                )));
            }
            if crate::key::numeric_integer(value)? != Some(count) {
                return Err(Error::bad_value("maxTimeMS has non-integral value"));
            }
            if count != 0 {
                deadline = Some(Instant::now() + Duration::from_millis(count as u64));
            }
        }
        crate::command::validate_generic_fields(command)?;
        let database = command.get_str("$db").unwrap();
        let target = command.values().next().expect("command name");
        let collection = match target {
            Bson::String(value) | Bson::Symbol(value) => value.as_str(),
            Bson::Binary(value) if value.subtype == BinarySubtype::Uuid => {
                return Err(Error::bad_value(
                    "Collection name must be provided. UUID is not valid in this context",
                ))
            }
            value => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!("collection name has invalid type {}", type_name(value)),
                ))
            }
        };
        let invalid = if collection.is_empty() {
            Some(format!("Invalid namespace specified: {database}"))
        } else if collection.starts_with('.') {
            Some(format!(
                "Collection names cannot start with '.': {collection}"
            ))
        } else if collection.contains(['$', '\0']) {
            Some(format!("Invalid collection name: {collection}"))
        } else {
            None
        };
        if let Some(message) = invalid {
            return Err(Error::new(73, "InvalidNamespace", message));
        }
        let mut request = Self {
            database,
            collection,
            upsert: false,
            remove: false,
            new: false,
            query: None,
            update: None,
            fields: None,
            sort: None,
            variables: None,
            collation: None,
            array_filters: None,
            hint: Hint::None,
            strict: command.get_bool("apiStrict").unwrap_or(false),
            bypass_timestamps: false,
            bypass_validation: false,
            deadline,
        };
        for (field, value) in command {
            if crate::command::validate_field_name(
                field,
                &[
                    "findAndModify",
                    "findandmodify",
                    "query",
                    "update",
                    "fields",
                    "sort",
                    "let",
                    "hint",
                    "collation",
                    "arrayFilters",
                    "remove",
                    "upsert",
                    "new",
                    "help",
                    "writeConcern",
                    "readConcern",
                    "maxTimeMS",
                    "bypassDocumentValidation",
                    "bypassEmptyTsReplacement",
                    "batchSize",
                    "singleBatch",
                ],
            )
            .is_err()
            {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field 'findAndModify.{field}' is an unknown field."),
                ));
            }
            match field.as_str() {
                Some("query") => request.query = object("findAndModify.query", value)?,
                Some("fields") => request.fields = object("findAndModify.fields", value)?,
                Some("sort") => request.sort = object("findAndModify.sort", value)?,
                Some("let") => request.variables = object("findAndModify.let", value)?,
                Some("collation") => request.collation = object("findAndModify.collation", value)?,
                Some("remove") => request.remove = flag(field, value)?,
                Some("new") => request.new = flag(field, value)?,
                Some("upsert") => request.upsert = flag(field, value)?,
                Some("bypassDocumentValidation") => {
                    request.bypass_validation = flag(field, value)?;
                }
                Some("bypassEmptyTsReplacement") => {
                    if request.strict {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            "bypassEmptyTsReplacement is not in API Version 1",
                        ));
                    }
                    request.bypass_timestamps = flag(field, value)?;
                }
                Some("update") => {
                    match value {
                        Bson::Document(_) => (),
                        Bson::Array(values) => {
                            if values
                                .iter()
                                .any(|value| !matches!(value, Bson::Document(_)))
                            {
                                return Err(Error::new(
                                    14,
                                    "TypeMismatch",
                                    "Each element of the 'pipeline' array must be an object",
                                ));
                            }
                        }
                        _ => {
                            return Err(parse_error(
                                "Update argument must be either an object or an array",
                            ))
                        }
                    }
                    request.update = Some(value);
                }
                Some("arrayFilters") => {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    let values = value
                        .as_array()
                        .ok_or_else(|| wrong_type("findAndModify.arrayFilters", value, "array"))?;
                    for (index, value) in values.iter().enumerate() {
                        object(&format!("findAndModify.arrayFilters.{index}"), value)?;
                    }
                    request.array_filters = Some(values);
                }
                Some("hint") => {
                    request.hint = Hint::parse(Some(value))
                        .map_err(|_| parse_error("Hint must be a string or an object"))?
                }
                Some("writeConcern") => {
                    // This command declares an optional object in its IDL.
                    // The concern's contents are parsed after the full envelope.
                    object("findAndModify.writeConcern", value)?;
                }
                Some("readConcern")
                    if crate::read_metadata::write_time_bound(command, "findAndModify")
                        .is_some() => {}
                Some("readConcern") => {
                    if let Some(concern) = object("request.readConcern", value)? {
                        for (field, value) in concern {
                            if field != "level" {
                                return Err(Error::unsupported(format!(
                                    "readConcern.{field} is not implemented"
                                )));
                            }
                            if matches!(value, Bson::Null | Bson::Undefined) {
                                continue;
                            }
                            let level = value
                                .as_str()
                                .ok_or_else(|| wrong_type("readConcern.level", value, "string"))?;
                            if level != "local" {
                                return Err(Error::new(72, "InvalidOptions", format!("Command findAndModify does not support {{ readConcern: {{ level: \"{level}\", provenance: \"clientSupplied\" }} }} :: caused by :: read concern not supported")));
                            }
                        }
                    }
                }
                Some("batchSize") => {
                    if !matches!(value, Bson::Null | Bson::Undefined) {
                        crate::key::numeric_i32(value)?.ok_or_else(|| {
                            wrong_type("findAndModify.batchSize", value, "number")
                        })?;
                    }
                }
                Some("singleBatch")
                    if !matches!(value, Bson::Null | Bson::Undefined | Bson::Boolean(_)) =>
                {
                    return Err(wrong_type("findAndModify.singleBatch", value, "bool"))
                }
                _ => (),
            }
        }
        // findAndModify still returns its normal result for w:0. Only its
        // concern validation is shared with the batch write commands.
        crate::write_concern::parse(command)?;
        if !request.remove && request.update.is_none() {
            return Err(parse_error(
                "Either an update or remove=true must be specified",
            ));
        }
        if request.remove {
            if request.update.is_some() {
                return Err(parse_error("Cannot specify both an update and remove=true"));
            }
            if request.upsert {
                return Err(parse_error(
                    "Cannot specify both upsert=true and remove=true ",
                ));
            }
            if request.new {
                return Err(parse_error("Cannot specify both new=true and remove=true; 'remove' always returns the deleted document"));
            }
            if request.array_filters.is_some() {
                return Err(parse_error("Cannot specify arrayFilters and remove=true"));
            }
        }
        if matches!(request.update, Some(Bson::Array(_))) && request.array_filters.is_some() {
            return Err(parse_error(
                "Cannot specify arrayFilters and a pipeline update",
            ));
        }
        if validate_pipeline {
            if let Some(Bson::Array(stages)) = request.update {
                crate::update_pipeline::Pipeline::validate_envelope(stages)?;
            }
        }
        Ok(request)
    }

    pub fn prepare(self, store: &Store) -> Result<Prepared<'a>> {
        self.prepare_in_context(
            store.update_clock(),
            store.expression_context(),
            None,
            false,
        )
    }

    fn prepare_in_context(
        self,
        clock: &crate::update_value::Clock,
        base: crate::expression::Context,
        constants: Option<&Document>,
        multi: bool,
    ) -> Result<Prepared<'a>> {
        let empty = Document::new();
        let ordering = crate::collation::current().resolve(self.collation)?;
        let _collation = ordering.enter();
        let mut context = base
            .with_api_strict(self.strict)
            .bind_let(self.variables.unwrap_or(&empty))?;
        if let Some(constants) = constants {
            if !matches!(self.update, Some(Bson::Array(_))) {
                return Err(Error::new(
                    51198,
                    "Location51198",
                    "Constant values may only be specified for pipeline updates",
                ));
            }
            context = context.bind_constants(constants)?;
        }
        let mut update = self
            .update
            .map(|value| {
                Update::parse_with_context(
                    value,
                    multi,
                    self.array_filters.unwrap_or_default(),
                    &context,
                )
            })
            .transpose()?;
        if !self.bypass_timestamps {
            if let Some(Update::Replacement(document)) = &mut update {
                clock.replace_empty_timestamps(document)?;
            }
        }
        let mut query = Query::parse_with_context(
            self.query.unwrap_or(&empty),
            &context.for_query(),
            self.upsert,
        )
        .map_err(|mut error| {
            if error.code == 224 && self.upsert {
                error.message =
                    b"$expr is not allowed in the query predicate for an upsert".to_vec();
            }
            error
        })?;
        query.normalize();
        let simple = query.fast_point_id().is_some()
            && !self.hint.explicit()
            && !update.as_ref().is_some_and(Update::needs_position);
        let sort = if simple {
            None
        } else {
            let sort = self.sort.map(Sort::parse_find).transpose()?.flatten();
            if let Some(sort) = &sort {
                sort.validate_distance(query.near().is_some())?;
                sort.validate_text_score(query.text().is_some())?;
            }
            sort
        };
        self.hint.natural_direction()?;
        Ok(Prepared {
            request: self,
            ordering,
            query,
            update,
            projection: None,
            context,
            sort,
            selection_indexes: Vec::new(),
            selected_text_score: None,
        })
    }
}

impl Prepared<'_> {
    fn prepare_projection(&mut self) -> Result<()> {
        let empty = Document::new();
        let projection = Projection::parse_with_context(
            self.request.fields.unwrap_or(&empty),
            &self
                .context
                .for_query()
                .with_text_score(self.query.text().is_some())
                .with_proximity(self.query.near().is_some()),
        )?;
        if self.request.new && projection.needs_position() {
            return Err(Error::bad_value(
                "cannot use a positional projection and return the new document",
            ));
        }
        if projection.needs_position() && self.query.uses_expression() {
            return Err(Error::new(
                224,
                "QueryFeatureNotAllowed",
                "$expr is not allowed with positional projection",
            ));
        }
        self.projection = Some(projection);
        Ok(())
    }
    fn check_deadline(&self) -> Result<()> {
        if self
            .request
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

    fn plan_error(&self, tx: &mut crate::storage::DocumentTransaction<'_>, error: Error) -> Error {
        error.with_plan_context(|attempted| {
            crate::query::PlanContext {
                sort: self.request.sort,
                limit: self.sort.as_ref().map(|_| 1),
                collation: self.request.collation.filter(|spec| !spec.is_empty()),
                ..crate::query::PlanContext::new(
                    self.request.database,
                    self.request.collection,
                    &self.query,
                )
            }
            .format_indexed(tx, attempted)
        })
    }

    pub fn finish(&self, applied: Applied) -> Result<Document> {
        let _collation = self.ordering.enter();
        let mut last = doc! {"n": i32::from(applied.matched || applied.inserted.is_some())};
        if !self.request.remove {
            last.insert("updatedExisting", applied.matched);
        }
        if let Some(id) = applied.inserted {
            last.insert("upserted", id);
        }
        let value = applied
            .image
            .map(|image| {
                self.projection
                    .as_ref()
                    .expect("selected collection has a projection")
                    .apply_with_score(image, &self.query, self.selected_text_score)
            })
            .transpose()
            .map_err(|error| {
                error.with_executor_context("Plan executor error during findAndModify")
            })?;
        Ok(
            doc! {"lastErrorObject": last, "value": value.map(Bson::Document).unwrap_or(Bson::Null), "ok": 1.0},
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_multi_updates_retry_each_candidate_without_skipping_or_double_counting() {
        use crate::document::{Context, Engine};
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..8 {
                    tx.insert("atomic", "rows", &doc! {"_id": id, "n": 0})?;
                }
                Ok(())
            })
            .unwrap();
        let engine = Engine::new(store.clone());
        let threads: Vec<_> = (0..4).map(|_| {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let mut context = Context::new(engine).unwrap();
                for _ in 0..4 {
                    let result = context.execute(&doc! {"update": "rows", "updates": [{"q": {}, "u": {"$inc": {"n": 1}}, "multi": true}], "$db": "atomic"}, 1);
                    assert_eq!(result.get_i32("n"), Ok(8), "{result:?}");
                    assert_eq!(result.get_i32("nModified"), Ok(8), "{result:?}");
                    assert!(!result.contains_key("writeErrors"), "{result:?}");
                }
            })
        }).collect();
        for thread in threads {
            thread.join().unwrap();
        }
        store
            .read_transaction(&mut worker, |tx| {
                for id in 0..8 {
                    assert_eq!(
                        tx.get("atomic", "rows", &id.into())?.unwrap().get_i32("n"),
                        Ok(16)
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn concurrent_upserts_recheck_empty_selection_and_insert_once() {
        use crate::document::{Context, Engine};
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let engine = Engine::new(store.clone());
        let threads: Vec<_> = (0..4).map(|_| {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let mut context = Context::new(engine).unwrap();
                let mut inserted = 0;
                for _ in 0..8 {
                    let result = context.execute(&doc! {"update": "rows", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": 1}}, "upsert": true}], "$db": "atomic"}, 1);
                    assert_eq!(result.get_i32("n"), Ok(1), "{result:?}");
                    assert!(!result.contains_key("writeErrors"), "{result:?}");
                    inserted += usize::from(result.contains_key("upserted"));
                }
                inserted
            })
        }).collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .sum::<usize>(),
            1
        );
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.get("atomic", "rows", &1.into())?.unwrap().get_i32("n"),
                    Ok(32)
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn concurrent_commands_return_their_own_committed_images() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("atomic", "rows", &doc! {"_id": 1, "n": 0})
            })
            .unwrap();
        let threads: Vec<_> = (0..8).map(|_| {
            let store = store.clone();
            std::thread::spawn(move || {
                let mut worker = store.attach_worker().unwrap();
                (0..16).map(|_| {
                    let command = doc! {"findAndModify": "rows", "query": {"_id": 1}, "update": {"$inc": {"n": 1}}, "new": true, "$db": "atomic"};
                    let mut prepared = Request::parse(&command).unwrap().prepare(&store).unwrap();
                    let applied = prepared.execute(&store, &mut worker).unwrap();
                    prepared.finish(applied).unwrap().get_document("value").unwrap().get_i32("n").unwrap()
                }).collect::<Vec<_>>()
            })
        }).collect();
        let mut images: Vec<_> = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        images.sort_unstable();
        assert_eq!(images, (1..=128).collect::<Vec<_>>());
        let stored = store
            .transaction(&mut worker, |tx| tx.get("atomic", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(stored.get_i32("n").unwrap(), 128);
    }
}
