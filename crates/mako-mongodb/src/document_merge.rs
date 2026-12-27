//! Terminal $merge writes use independent transactions. An error in one
//! write must not roll back successful writes to other keys in the batch.
use crate::{
    aggregate::Pipeline,
    catalog::Snapshot,
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    hint::Hint,
    query::Query,
    storage::{DocumentTransaction, Store, Worker},
    update::Update,
};
use bson::{doc, Bson, Document, FieldName};
use std::collections::BTreeSet;

#[derive(Clone)]
enum Matched {
    Merge,
    Replace,
    Keep,
    Fail,
    Pipeline(Vec<Bson>),
}

#[derive(Clone, Copy)]
enum Unmatched {
    Insert,
    Discard,
    Fail,
}

#[derive(Clone)]
pub(super) struct Merge {
    matched: Matched,
    unmatched: Unmatched,
    on: BTreeSet<String>,
    explicit_on: bool,
    bindings: Vec<(FieldName, Expression)>,
    context: Context,
}

fn namespace<'a>(value: &'a Bson, default: &'a str) -> Result<(&'a str, &'a str)> {
    let (db, collection) = match value {
        Bson::String(name) => (default, name.as_str()),
        Bson::Document(ns) => {
            for (key, v) in ns {
                match key.as_str() {
                    Some("coll" | "db")
                        if !matches!(v, Bson::String(_) | Bson::Null | Bson::Undefined) =>
                    {
                        return Err(wrong_type(&format!("into.{key}"), v, "string"))
                    }
                    Some("coll" | "db") => (),
                    _ => return Err(unknown("into", key)),
                }
            }
            let coll = ns.get_str("coll").ok().filter(|s| !s.is_empty()).ok_or_else(|| {
                Error::new(
                    5786801,
                    "Location5786801",
                    "$merge 'into' field must specify a 'coll' that is not empty, null or undefined",
                )
            })?;
            let db = ns
                .get_str("db")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or(default);
            (db, coll)
        }
        _ => {
            return Err(Error::new(
                51178,
                "Location51178",
                format!(
                    "$merge 'into' field  must be either a string or an object, but found {}",
                    bson_type_name(value)
                ),
            ))
        }
    };
    if collection.is_empty() {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid $merge target namespace: '{db}'"),
        ));
    }
    if db.contains('.') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("'.' is an invalid character in a db name: {db}"),
        ));
    }
    if db.len() > 63 || db.contains([' ', '\\', '/', '"', '\0']) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid $merge target namespace: '{db}.{collection}'"),
        ));
    }
    crate::collection_stats::validate_namespace(db, collection)?;
    if matches!(db, "local" | "config" | "admin") {
        return Err(Error::new(
            31320,
            "Location31320",
            format!("Cannot $merge to internal database: {db}"),
        ));
    }
    if collection.starts_with("system.") {
        return Err(Error::new(
            31319,
            "Location31319",
            format!("Cannot $merge to special collection: {collection}"),
        ));
    }
    Ok((db, collection))
}

fn on_fields(value: Option<&Bson>) -> Result<BTreeSet<String>> {
    let fields = match value {
        None => return Ok(BTreeSet::from(["_id".to_owned()])),
        Some(item @ Bson::String(_)) => std::slice::from_ref(item),
        Some(Bson::Array(items)) => items.as_slice(),
        Some(v) => {
            return Err(Error::new(
                51186,
                "Location51186",
                format!(
                "$merge 'on' field  must be either a string or an array of strings, but found {}",
                bson_type_name(v)
            ),
            ))
        }
    };
    if fields.is_empty() {
        return Err(Error::new(
            51187,
            "Location51187",
            "If explicitly specifying $merge 'on', must include at least one field",
        ));
    }
    let mut names = BTreeSet::new();
    for field in fields {
        let path = field.as_str().ok_or_else(|| {
            Error::new(
                51134,
                "Location51134",
                format!(
                    "$merge 'on' array elements must be strings, but found {}",
                    bson_type_name(field)
                ),
            )
        })?;
        crate::expression::field_path(path)?;
        if !names.insert(path.to_owned()) {
            return Err(Error::new(
                31465,
                "Location31465",
                format!("Found a duplicate field '{path}'"),
            ));
        }
    }
    Ok(names)
}

fn invalid_mode(field: &str, value: &str) -> Error {
    Error::bad_value(format!(
        "Enumeration value '{value}' for field '{field}' is not a valid value."
    ))
}

impl Merge {
    pub(super) fn parse(
        value: &Bson,
        database: &str,
        context: &Context,
    ) -> Result<(Self, String, String)> {
        let empty = Document::new();
        let spec = match value {
            Bson::String(_) => &empty,
            Bson::Document(spec) => spec,
            _ => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "$merge requires a string or object argument, but found {}",
                        bson_type_name(value)
                    ),
                ))
            }
        };
        for key in spec.keys() {
            if !matches!(
                key.as_str(),
                Some("into" | "on" | "whenMatched" | "whenNotMatched" | "let")
            ) {
                return Err(unknown("$merge", key));
            }
        }
        let into = if value.as_str().is_some() {
            value
        } else {
            spec.get("into").ok_or_else(|| missing("$merge.into"))?
        };
        let (db, coll) = namespace(into, database)?;
        let on = on_fields(spec.get("on"))?;
        let (matched, mode) = match spec.get("whenMatched") {
            None => (Matched::Merge, "merge"),
            Some(Bson::Array(stages)) => (Matched::Pipeline(stages.clone()), "pipeline"),
            Some(Bson::String(s)) => (
                match s.as_str() {
                    "merge" => Matched::Merge,
                    "replace" => Matched::Replace,
                    "keepExisting" => Matched::Keep,
                    "fail" => Matched::Fail,
                    _ => return Err(invalid_mode("whenMatched", s)),
                },
                s.as_str(),
            ),
            Some(v) => {
                return Err(Error::new(
                    51191,
                    "Location51191",
                    format!(
                    "$merge 'whenMatched' field  must be either a string or an array, but found {}",
                    bson_type_name(v)
                ),
                ))
            }
        };
        let absent = match spec.get("whenNotMatched") {
            None | Some(Bson::Null | Bson::Undefined) => "insert",
            Some(v) => v
                .as_str()
                .ok_or_else(|| wrong_type("$merge.whenNotMatched", v, "string"))?,
        };
        let unmatched = match absent {
            "insert" => Unmatched::Insert,
            "discard" => Unmatched::Discard,
            "fail" => Unmatched::Fail,
            _ => return Err(invalid_mode("$merge.whenNotMatched", absent)),
        };
        if matches!(matched, Matched::Fail | Matched::Keep)
            && !matches!(unmatched, Unmatched::Insert)
        {
            return Err(Error::new(
                51181,
                "Location51181",
                format!("Combination of $merge modes 'whenMatched: {mode}' and 'whenNotMatched: {absent}' is not supported"),
            ));
        }
        let mut bindings = Vec::new();
        if let Some(v) = spec
            .get("let")
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
        {
            let variables = v
                .as_document()
                .ok_or_else(|| wrong_type("$merge.let", v, "object"))?;
            if !matches!(matched, Matched::Pipeline(_)) {
                return Err(Error::new(
                    51199,
                    "Location51199",
                    format!("Cannot use 'let' variables with 'whenMatched: {mode}' mode"),
                ));
            }
            let mut validation = context.clone();
            for (key, value) in variables {
                if key == "new" {
                    if value.as_str() != Some("$$ROOT") {
                        return Err(Error::new(
                            51273,
                            "Location51273",
                            "'let' may not define a value for the reserved 'new' variable other than '$$ROOT'",
                        ));
                    }
                    continue;
                }
                validation.define_local(key)?;
                bindings.push((key.clone(), Expression::parse(value, context)?));
            }
        }
        if let Matched::Pipeline(stages) = &matched {
            if stages.iter().any(|stage| stage.as_document().is_none()) {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "Each element of the 'pipeline' array must be an object",
                ));
            }
            crate::update_pipeline::Pipeline::validate_envelope(stages)?;
        }
        Ok((
            Self {
                matched,
                unmatched,
                on,
                explicit_on: spec.contains_key("on"),
                bindings,
                context: context.clone(),
            },
            db.into(),
            coll.into(),
        ))
    }

    fn by_id(&self) -> bool {
        self.on.len() == 1 && self.on.contains("_id")
    }

    #[cfg(target_os = "linux")]
    pub(super) fn forward(&self, stage: &mut Document) -> Result<Document> {
        if !self.explicit_on {
            stage
                .get_document_mut("$merge")
                .expect("merge stage")
                .remove("on");
        }
        self.context.output_constants()
    }

    pub(super) fn explain(&self, db: &str, name: &str) -> Result<Document> {
        let on = if self.on.len() == 1 {
            Bson::String(self.on.first().unwrap().clone())
        } else {
            Bson::Array(self.on.iter().cloned().map(Bson::String).collect())
        };
        let mut spec = bson::doc! {"into":{"db":db,"coll":name},"on":on};
        let matched = match &self.matched {
            Matched::Merge => Bson::from("merge"),
            Matched::Replace => Bson::from("replace"),
            Matched::Keep => Bson::from("keepExisting"),
            Matched::Fail => Bson::from("fail"),
            Matched::Pipeline(values) => {
                let mut vars = Document::new();
                for (key, expr) in &self.bindings {
                    vars.insert(
                        key,
                        expr.serialize_for_plan()?
                            .materialize(crate::expression::MAX_RESULT_BYTES)?,
                    );
                }
                vars.insert("new", "$$ROOT");
                spec.insert("let", vars);
                Bson::Array(values.clone())
            }
        };
        spec.insert("whenMatched", matched);
        spec.insert(
            "whenNotMatched",
            match self.unmatched {
                Unmatched::Insert => "insert",
                Unmatched::Discard => "discard",
                Unmatched::Fail => "fail",
            },
        );
        Ok(bson::doc! {"$merge":spec})
    }

    pub(super) fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        coll: &str,
    ) -> Result<()> {
        if self.explicit_on {
            tx.merge_index(db, coll, &self.on)?;
        }
        Ok(())
    }

    fn filter(&self, row: &mut Document) -> Result<Document> {
        if self.on.contains("_id") && !row.contains_key("_id") {
            row.insert("_id", crate::object_id::on_member());
        }
        let mut filter = Document::new();
        for field in &self.on {
            let mut value = None;
            let mut parent = Some(&*row);
            for part in field.split('.') {
                value = parent.and_then(|obj| obj.get(part));
                if matches!(value, Some(Bson::Array(_))) {
                    return Err(Error::new(
                        51185,
                        "Location51185",
                        format!("$merge write error: 'on' field '{field}' is an array"),
                    ));
                }
                parent = value.and_then(Bson::as_document);
            }
            let Some(value) = value.filter(|v| !matches!(v, Bson::Null | Bson::Undefined)) else {
                return Err(Error::new(51132,"Location51132",format!("$merge write error: 'on' field '{field}' cannot be missing, null, undefined or an array")));
            };
            filter.insert(field, doc! {"$eq":value.clone()});
        }
        Ok(filter)
    }

    fn select(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        coll: &str,
        row: &Document,
        filter: &Document,
        hint: &Hint,
    ) -> Result<Option<Document>> {
        if self.by_id() {
            return tx.get(db, coll, row.get("_id").expect("merge key was prepared"));
        }
        let generation = tx.collection_generation(db, coll)?;
        let mut cursor = Pipeline::parse(
            &[Bson::Document(doc! {"$match":filter.clone()})],
            &self.context,
            true,
            hint,
        )?;
        cursor.resolve_hint(tx, db, coll, hint, generation.is_some())?;
        let (mut matches, _) = cursor.page(tx, db, coll, generation, 1)?;
        Ok(matches.pop())
    }

    // Pipeline syntax is checked when the first source row reaches the writer,
    // even for inserts. Bind each expression against the incoming row and
    // apply the resulting update to the existing destination row.
    fn pipeline(&self, stages: &[Bson], row: &Document) -> Result<Update> {
        for stage in stages {
            let name = stage
                .as_document()
                .and_then(|d| d.keys().next())
                .expect("validated stage");
            if !matches!(
                name.as_str(),
                Some(
                    "$project" | "$unset" | "$set" | "$addFields" | "$replaceRoot" | "$replaceWith"
                )
            ) {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    format!("{name} is not allowed to be used within an update"),
                ));
            }
        }
        let mut context = self.context.clone();
        let input = Value::from_document(row.clone())?;
        context.bind_lookup(&"new".into(), Some(input.clone()));
        for (name, expr) in &self.bindings {
            context.bind_lookup(name, expr.evaluate(&input, None)?);
        }
        crate::update_pipeline::Pipeline::parse(stages, &context).map(Update::Pipeline)
    }

    fn write(
        &self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        coll: &str,
        row: Document,
        filter: &Document,
    ) -> Result<()> {
        // Recheck secondary uniqueness against the write snapshot before
        // switching to the destination's matching and update semantics.
        let hint = if self.by_id() {
            Hint::None
        } else {
            tx.merge_index(db, coll, &self.on)?
        };
        let _destination = tx.namespace_ordering(db, coll)?.resolve(None)?.enter();
        if matches!(self.matched, Matched::Fail) {
            return tx.insert_output(db, coll, &row).map_err(|error| {
                if error.code == 11000 {
                    error.with_context(
                        "$merge with whenMatched: fail found an existing document with the same values for the 'on' fields",
                    )
                } else {
                    error
                }
            });
        }
        let pipeline = if let Matched::Pipeline(stages) = &self.matched {
            Some(self.pipeline(stages, &row)?)
        } else {
            None
        };
        let Some(old) = self.select(tx, db, coll, &row, filter, &hint)? else {
            return match self.unmatched {
                Unmatched::Insert => tx.insert_output(db, coll, &row),
                Unmatched::Discard => Ok(()),
                Unmatched::Fail => Err(Error::new(
                    13113,
                    "MergeStageNoMatchingDocument",
                    "$merge could not find a matching document in the target collection for at least one document in the source collection",
                )),
            };
        };
        let update = match &self.matched {
            Matched::Replace => Update::Replacement(row),
            Matched::Keep => return Ok(()),
            Matched::Merge => Update::parse_with_context(
                &Bson::Document(doc! {"$set":row}),
                false,
                &[],
                &self.context,
            )?,
            Matched::Pipeline(_) => pipeline.expect("pipeline was parsed before matching"),
            Matched::Fail => unreachable!(),
        };
        let query = Query::parse(filter)?;
        let record = tx.document_reference(db, coll, &old)?;
        let new = tx.evaluate_update(&old, &query, &update, false, false).map_err(|error| {
            if error.code == 66 {
                error.with_context(
                    "$merge failed to update the matching document, did you attempt to modify the _id or the shard key?",
                )
            } else {
                error
            }
        })?;
        tx.update_scanned(db, coll, &record, old, new)?;
        Ok(())
    }

    pub(super) fn publish(
        &self,
        store: &Store,
        worker: &mut Worker,
        db: &str,
        coll: &str,
        bypass: bool,
        mut snapshot: Snapshot,
    ) -> Result<()> {
        if db.contains('$') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid namespace: {db}.{coll}"),
            ));
        }
        if coll.contains('$') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid collection name: {coll}"),
            ));
        }
        loop {
            crate::session_cache::check_interrupt()?;
            // Snapshot pages are also bounded by BSON bytes. Validate all
            // join keys before making any part of the current batch visible.
            let (mut rows, more) = snapshot.page(crate::MAX_WRITE_BATCH_SIZE)?;
            let mut filters = Vec::with_capacity(rows.len());
            for row in &mut rows {
                crate::session_cache::check_interrupt()?;
                filters.push(self.filter(row)?);
            }
            let mut failure = None;
            for (row, filter) in rows.into_iter().zip(filters) {
                crate::session_cache::check_interrupt()?;
                let result = store.transaction(worker, |tx| {
                    tx.bypass_document_validation(bypass);
                    self.write(tx, db, coll, row, &filter)
                });
                if let Err(error) = result {
                    if error.code == 166 {
                        return Err(crate::view::read_only(db, coll));
                    }
                    // Writes in a merge batch are unordered. Keep the first
                    // write error and finish independent writes in that batch.
                    if !matches!(error.code, 66 | 11000 | 121 | 13113) {
                        return Err(error);
                    }
                    let error = if error.code == 11000 && !matches!(self.matched, Matched::Fail) {
                        error.with_context("$merge failed due to a DuplicateKey error")
                    } else {
                        error
                    };
                    failure.get_or_insert(error);
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
            if !more {
                return Ok(());
            }
        }
    }
}
