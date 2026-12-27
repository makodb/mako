//! Breadth-first recursive joins. One foreign pipeline per depth applies the
//! view and restriction before discovering outgoing edges. Visits are local
//! to an input document, so separate roots never share distances.
use super::{
    lookup, Bson, Context, Document, DocumentTransaction, Error, Hint, Pipeline, Query, Result,
    Value,
};
use crate::{
    command::bson_type_name,
    expression::{Dependencies, Expression},
};
use bson::{doc, FieldName, FieldPath};
use std::collections::{HashMap, HashSet};

pub(super) struct GraphLookup {
    collection: String,
    start: Expression,
    outgoing: Vec<FieldName>,
    incoming: FieldName,
    incoming_path: Vec<FieldName>,
    cache: Cache,
    output: Vec<FieldName>,
    depth: Option<Vec<FieldName>>,
    max_depth: i64,
    restriction: Option<Document>,
    random_filter: bool,
    context: Context,
    allow_disk: bool,
}

fn collection(spec: &Document, context: &Context) -> Result<String> {
    let Some(from) = spec.get("from") else {
        let mut message = b"missing 'from' option to $graphLookup stage specification: ".to_vec();
        crate::bson_diagnostic::document(&mut message, spec)?;
        return Err(Error::from_bytes(9, "FailedToParse", message));
    };
    if let Some(ns) = from.as_document() {
        for key in ns.keys() {
            if key != "db" && key != "coll" {
                return Err(crate::ddl_request::unknown("from", key));
            }
        }
        let db = ns.get_str("db").unwrap_or("");
        let coll = ns.get_str("coll").unwrap_or("");
        return Err(Error::new(9, "FailedToParse", format!(
            "$graphLookup with syntax {{from: {{db:<>, coll:<>}},..}} is not supported for db: {db} and coll: {coll}"
        )));
    }
    let name = from.as_str().ok_or_else(|| {
        Error::new(
            9,
            "FailedToParse",
            format!(
                "$graphLookup 'from' field must be a string, but found {}",
                bson_type_name(from)
            ),
        )
    })?;
    if name.is_empty() {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("invalid $graphLookup namespace: {}", context.database()),
        ));
    }
    if name.contains('\0') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    if name.starts_with('.') {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Collection names cannot start with '.': {name}"),
        ));
    }
    Ok(name.to_owned())
}

fn max_depth(value: &Bson) -> Result<i64> {
    let depth = crate::key::numeric_i64(value)?.ok_or_else(|| {
        Error::new(
            40100,
            "Location40100",
            format!(
                "maxDepth must be numeric, found type: {}",
                bson_type_name(value)
            ),
        )
    })?;
    if depth < 0 {
        return Err(Error::new(
            40101,
            "Location40101",
            format!("maxDepth requires a nonnegative argument, found: {depth}"),
        ));
    }
    if crate::key::numeric_integer(value)?.is_none() {
        return Err(Error::new(
            40102,
            "Location40102",
            format!("maxDepth could not be represented as a long long: {depth}"),
        ));
    }
    Ok(depth)
}

fn required() -> Error {
    Error::new(40105, "Location40105", "$graphLookup requires 'from', 'as', 'startWith', 'connectFromField', and 'connectToField' to be specified.")
}

impl GraphLookup {
    pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Self> {
        let spec = operand.as_document().ok_or_else(|| {
            Error::new(
                9,
                "FailedToParse",
                format!(
                    "the $graphLookup stage specification must be an object, but found {}",
                    bson_type_name(operand)
                ),
            )
        })?;
        let collection = collection(spec, context)?;
        let mut start = None;
        let mut outgoing = None;
        let mut incoming = None;
        let mut output = None;
        let mut depth = None;
        let mut limit = i64::MAX;
        let mut restriction = None;
        let mut dependencies = Dependencies::default();
        for (key, value) in spec {
            match key.as_str() {
                Some("from") => (),
                Some("startWith") => start = Some(Expression::parse(value, context)?),
                Some("maxDepth") => limit = max_depth(value)?,
                Some("restrictSearchWithMatch") => {
                    let filter = value.as_document().ok_or_else(|| {
                        Error::new(
                            40185,
                            "Location40185",
                            format!(
                                "restrictSearchWithMatch must be an object, found {}",
                                bson_type_name(value)
                            ),
                        )
                    })?;
                    Query::parse_catalog(filter, context)
                        .map_err(|error| {
                            error.with_context(
                                "Failed to parse 'restrictSearchWithMatch' option to $graphLookup",
                            )
                        })?
                        .dependencies(&mut dependencies);
                    restriction = Some(filter.clone());
                }
                Some("as" | "connectFromField" | "connectToField" | "depthField") => {
                    let path = value.as_string_bytes().ok_or_else(|| {
                        Error::new(
                            40103,
                            "Location40103",
                            format!(
                                "expected string as argument for {key}, found: {}",
                                bson_type_name(value)
                            ),
                        )
                    })?;
                    match key.as_str() {
                        Some("as") => output = Some(path),
                        Some("connectFromField") => outgoing = Some(path),
                        Some("connectToField") => incoming = Some(path),
                        _ => depth = Some(lookup::field_path(path)?),
                    }
                }
                _ => {
                    return Err(Error::new(
                        40104,
                        "Location40104",
                        format!("Unknown argument to $graphLookup: {key}"),
                    ))
                }
            }
        }
        let incoming = incoming.filter(|p| !p.is_empty()).ok_or_else(required)?;
        let outgoing = outgoing.filter(|p| !p.is_empty()).ok_or_else(required)?;
        let output = output.filter(|p| !p.is_empty()).ok_or_else(required)?;
        let start = start.ok_or_else(required)?;
        Ok(Self {
            collection,
            start,
            outgoing: lookup::field_path(outgoing)?,
            incoming: incoming.into(),
            incoming_path: lookup::field_path(incoming)?,
            cache: Cache::default(),
            output: lookup::field_path(output)?,
            depth,
            max_depth: limit,
            restriction,
            random_filter: dependencies.random,
            context: context.subpipeline()?.without_local_tracking(),
            allow_disk,
        })
    }

    pub(super) fn output_path(&self) -> &[FieldName] {
        &self.output
    }

    pub(super) fn dependencies(&mut self, dependencies: &mut Dependencies) {
        self.start.dependencies(dependencies);
        dependencies.random |= self.random_filter;
        if self.output.len() > 1 {
            dependencies.insert(&self.output[..1]);
        }
    }

    pub(super) fn describe(&self) -> Result<Document> {
        let path = |p: &[FieldName]| Bson::from_string_bytes(p.join_names(".").as_bytes().to_vec());
        let mut spec = doc! {
            "from": &self.collection,
            "as": path(&self.output),
            "connectToField": path(&self.incoming_path),
            "connectFromField": path(&self.outgoing),
            "startWith": self.start.serialize_for_plan()?.materialize(crate::expression::MAX_RESULT_BYTES)?,
        };
        if let Some(depth) = &self.depth {
            spec.insert("depthField", path(depth));
        }
        if self.max_depth != i64::MAX {
            spec.insert("maxDepth", self.max_depth);
        }
        if let Some(restriction) = &self.restriction {
            spec.insert("restrictSearchWithMatch", restriction.clone());
        }
        Ok(doc! {"$graphLookup":spec})
    }

    pub(super) fn uses_random(&mut self) -> bool {
        self.random_filter || self.start.uses_random()
    }

    fn matches(&self, keys: Vec<Bson>) -> Document {
        let mut conditions = Vec::new();
        if let Some(filter) = &self.restriction {
            conditions.push(filter.clone());
        }
        // Ordinary $in also matches missing paths for null. Only explicit
        // nulls are edges when traversing a graph.
        let exists = keys
            .iter()
            .any(|v| matches!(v, Bson::Null | Bson::Undefined));
        let mut condition = doc! {"$in":keys};
        if exists {
            condition.insert("$exists", true);
        }
        conditions.push(Document::from_iter([(
            self.incoming.clone(),
            Bson::Document(condition),
        )]));
        doc! {"$match":{"$and":conditions}}
    }

    pub(super) fn clear(&mut self) {
        self.cache = Cache::default();
    }

    pub(super) fn apply(
        &mut self,
        input: &Value,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
    ) -> Result<Value> {
        let mut search = Search::default();
        if let Some(start) = self.start.evaluate(input, None)? {
            start.validate_planned_expression()?;
            search.enqueue(&start, &[])?;
        }
        let (source, view) = tx.resolve_view(database, &self.collection)?;
        let _physical = tx.source_ordering(database, &source)?.enter();
        let generation = tx
            .collection_read_identity(database, &source)?
            .map(|id| id.0);
        for depth in 0..=self.max_depth {
            if search.frontier.is_empty() {
                break;
            }
            crate::session_cache::check_interrupt()?;
            let mut keys = Vec::new();
            let mut queried = HashSet::new();
            for (key, value) in search.take_frontier() {
                if let Some(cached) = self.cache.rows.get(&key) {
                    for row in cached {
                        self.visit(&mut search, row.clone(), database, depth)?;
                    }
                } else {
                    queried.insert(key);
                    keys.push(value);
                }
            }
            if self.cache.bytes > MEMORY_LIMIT - search.retained {
                self.clear();
            }
            if keys.is_empty() {
                continue;
            }
            let mut stages = view.clone();
            stages.push(Bson::Document(self.matches(keys)));
            let mut pipeline =
                Pipeline::parse(&stages, &self.context, self.allow_disk, &Hint::None)?;
            pipeline.set_api_strict(self.context.api_strict());
            pipeline.resolve_hint(tx, database, &source, &Hint::None, generation.is_some())?;
            let mut caching = true;
            loop {
                crate::session_cache::check_interrupt()?;
                let (rows, more) = pipeline.page_values(tx, database, &source, generation)?;
                for row in rows {
                    self.visit(&mut search, row.clone(), database, depth)?;
                    if caching {
                        caching = self.cache.record(
                            &row,
                            &self.incoming_path,
                            &queried,
                            MEMORY_LIMIT - search.retained,
                        )?;
                    }
                }
                if !more {
                    break;
                }
            }
        }
        Ok(lookup::write(
            input,
            &self.output,
            Value::array(search.rows),
        ))
    }

    fn visit(&self, search: &mut Search, mut row: Value, database: &str, depth: i64) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        let id = row.get("_id").ok_or_else(|| Error::new(40271, "Location40271", format!(
            "Documents in the '{database}.{}' namespace must contain an _id for de-duplication in $graphLookup",self.collection)))?;
        id.validate_planned_field()?;
        let id = crate::key::encode_id(&id.materialize(MEMORY_LIMIT)?)?;
        let bytes = id.len();
        if !search.visited.insert(id) {
            return Ok(());
        }
        if let Some(path) = &self.depth {
            row = lookup::write(&row, path, Value::from_bson(Bson::Int64(depth))?);
        }
        search.retain(row.memory().max(row.bytes()).saturating_add(bytes))?;
        if depth < self.max_depth {
            search.enqueue(&row, &self.outgoing)?;
        }
        search.rows.push(row);
        Ok(())
    }
}

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

// Keep only positive results for keys that were actually searched. A row
// with keys [A, B] returned by a search for A says nothing about other B
// rows. Always cache the original document, before depthField is written.
#[derive(Default)]
struct Cache {
    rows: HashMap<Vec<u8>, Vec<Value>>,
    bytes: usize,
}

impl Cache {
    fn record(
        &mut self,
        row: &Value,
        path: &[FieldName],
        queried: &HashSet<Vec<u8>>,
        budget: usize,
    ) -> Result<bool> {
        let mut values = Vec::new();
        lookup::collect(row, path, &mut values);
        for value in values {
            if value.is_missing() {
                continue;
            }
            crate::session_cache::check_interrupt()?;
            value.validate_planned_field()?;
            let key = crate::collation::key(&value.materialize(MEMORY_LIMIT)?)?;
            if !queried.contains(&key) {
                continue;
            }
            self.bytes = self
                .bytes
                .saturating_add(row.memory().max(row.bytes()))
                .saturating_add(key.len());
            if self.bytes > budget {
                // Never leave a partially cached key for the next input.
                *self = Self::default();
                return Ok(false);
            }
            self.rows.entry(key).or_default().push(row.clone());
        }
        Ok(true)
    }
}

#[derive(Default)]
struct Search {
    rows: Vec<Value>,
    visited: HashSet<Vec<u8>>,
    retained: usize,
    frontier: HashMap<Vec<u8>, Bson>,
    frontier_bytes: usize,
}

impl Search {
    fn retain(&mut self, bytes: usize) -> Result<()> {
        self.retained = self.retained.saturating_add(bytes);
        if self.retained > MEMORY_LIMIT {
            return Err(Error::new(
                40099,
                "Location40099",
                "$graphLookup reached maximum memory consumption",
            ));
        }
        Ok(())
    }

    fn enqueue(&mut self, row: &Value, path: &[FieldName]) -> Result<()> {
        let mut values = Vec::new();
        lookup::collect(row, path, &mut values);
        for value in values {
            if value.is_missing() {
                continue;
            }
            crate::session_cache::check_interrupt()?;
            value.validate_planned_field()?;
            let key = value.materialize(MEMORY_LIMIT)?;
            if key.as_document().is_some_and(crate::query::is_expression) {
                return Err(Error::bad_value("cannot nest $ under $in"));
            }
            let encoded = crate::collation::key(&key)?;
            let bytes = value
                .memory()
                .max(value.bytes())
                .saturating_add(encoded.len());
            if self.frontier.insert(encoded, key).is_none() {
                self.retain(bytes)?;
                self.frontier_bytes += bytes;
            }
        }
        Ok(())
    }

    fn take_frontier(&mut self) -> HashMap<Vec<u8>, Bson> {
        self.retained -= std::mem::take(&mut self.frontier_bytes);
        std::mem::take(&mut self.frontier)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_does_not_leave_a_partial_result_for_a_key() {
        let mut cache = Cache::default();
        let keys = HashSet::from([crate::ordered_key::encode(&Bson::Int32(1)).unwrap()]);
        let path = [FieldName::from("key")];
        let first = Value::from_document(doc! {"_id": 1, "key": [1, 2]}).unwrap();
        let second = Value::from_document(doc! {"_id": 2, "key": 1}).unwrap();
        assert!(cache.record(&first, &path, &keys, MEMORY_LIMIT).unwrap());
        assert_eq!(cache.rows.len(), 1);
        assert!(!cache.record(&second, &path, &keys, cache.bytes).unwrap());
        assert!(cache.rows.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn frontier_deduplicates_numeric_types_and_releases_its_budget() {
        let mut search = Search::default();
        let keys = Value::from_bson(Bson::Array(vec![1.into(), 1_i64.into(), 1.0.into()])).unwrap();
        search.enqueue(&keys, &[]).unwrap();
        assert!(search.retained > 0);
        assert_eq!(search.take_frontier().len(), 1);
        assert_eq!(search.retained, 0);
        search.retain(MEMORY_LIMIT).unwrap();
        assert_eq!(search.enqueue(&keys, &[]).unwrap_err().code, 40099);
    }
}
