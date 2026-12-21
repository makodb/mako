//! Durable query settings for one voting member. The identifier is opaque.
//! Only the shape grammar below participates. Unsupported commands cannot
//! inherit a setting by silently discarding a predicate or stage.
use crate::{
    error::{Error, Result},
    expression_value::Value,
    plan_cache::filters::Filter,
    replica::Node,
    storage::{DocumentTransaction, Store, Worker},
};
use bson::{doc, Bson, Document};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, RwLock},
};

fn unsupported() -> Error {
    Error::unsupported("unsupported query shape for query settings")
}

fn literal(value: &Bson) -> Result<&'static str> {
    match value {
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => Ok("?number"),
        Bson::String(_) => Ok("?string"),
        Bson::ObjectId(_) => Ok("?objectId"),
        Bson::DateTime(_) => Ok("?date"),
        Bson::Boolean(_) => Ok("?bool"),
        Bson::Null => Ok("?null"),
        _ => Err(unsupported()),
    }
}

fn predicate(value: &Bson) -> Result<Document> {
    let mut result = Document::new();
    let fields = value.as_document().ok_or_else(unsupported)?;
    for (key, value) in fields {
        let key = key
            .as_str()
            .filter(|name| !name.starts_with('$') && !name.is_empty())
            .ok_or_else(unsupported)?;
        let mut normalized = Document::new();
        match value {
            Bson::Document(ops) if !ops.is_empty() => {
                for (op, v) in ops {
                    let op = op.as_str().ok_or_else(unsupported)?;
                    if !matches!(op, "$gt" | "$gte" | "$lt" | "$lte" | "$eq" | "$ne") {
                        return Err(unsupported());
                    }
                    normalized.insert(op, literal(v)?);
                }
            }
            scalar => {
                normalized.insert("$eq", literal(scalar)?);
            }
        }
        result.insert(key, normalized);
    }
    Ok(result)
}

fn ordering(value: &Bson) -> Result<Document> {
    let mut sort = Document::new();
    for (k, v) in value.as_document().ok_or_else(unsupported)? {
        let name = k
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(unsupported)?;
        let dir = match v {
            Bson::Int32(d @ (-1 | 1)) => *d,
            Bson::Int64(d @ (-1 | 1)) => *d as i32,
            _ => return Err(unsupported()),
        };
        sort.insert(name, dir);
    }
    Ok(sort)
}

struct Shape {
    id: String,
    debug: Document,
}

impl Shape {
    fn parse(command: &Document) -> Result<Self> {
        let name = crate::command::command_name(command)?;
        let db = command.get_str("$db").map_err(|_| unsupported())?;
        let coll = command.get_str(name).map_err(|_| unsupported())?;
        crate::collection_stats::validate_namespace(db, coll)?;
        let mut debug = doc! {"cmdNs":{"db":db, "coll":coll}, "command":name};
        let allowed: &[&str] = match name {
            "find" => {
                if let Some(filter) = command.get("filter") {
                    debug.insert("filter", predicate(filter)?);
                }
                if let Some(sort) = command.get("sort") {
                    debug.insert("sort", ordering(sort)?);
                }
                &["filter", "sort", "batchSize", "singleBatch"]
            }
            "distinct" => {
                debug.insert("key", command.get_str("key").map_err(|_| unsupported())?);
                if let Some(query) = command.get("query") {
                    debug.insert("query", predicate(query)?);
                }
                &["key", "query"]
            }
            "aggregate" => {
                let mut pipeline = Vec::new();
                for stage in command.get_array("pipeline").map_err(|_| unsupported())? {
                    let op = stage
                        .as_document()
                        .filter(|d| d.len() == 1)
                        .ok_or_else(unsupported)?;
                    pipeline.push(match (op.get("$match"), op.get("$sort")) {
                        (Some(p), _) => doc! {"$match": predicate(p)?},
                        (_, Some(s)) => doc! {"$sort": ordering(s)?},
                        _ => return Err(unsupported()),
                    });
                }
                debug.insert("pipeline", pipeline);
                &["pipeline", "cursor", "explain"]
            }
            _ => return Err(unsupported()),
        };
        for field in command.keys().skip(1) {
            let key = field.as_str().ok_or_else(unsupported)?;
            if key != "hint"
                && !allowed.contains(&key)
                && !crate::request_metadata::FIELDS.contains(&key)
            {
                return Err(unsupported());
            }
        }
        let id = format!("{:X}", Sha256::digest(crate::codec::encode(&debug)?));
        Ok(Self { id, debug })
    }

    fn hints(&self, value: &Bson) -> Result<Arc<Filter>> {
        let spec = match value {
            Bson::Document(d) => d,
            Bson::Array(items) if items.len() == 1 => {
                items[0].as_document().ok_or_else(unsupported)?
            }
            _ => return Err(unsupported()),
        };
        let ns = spec.get_document("ns").map_err(|_| unsupported())?;
        let own = self
            .debug
            .get_document("cmdNs")
            .map_err(|_| unsupported())?;
        if self.debug.get_str("command") != Ok("find")
            || ns.get_str("db") != own.get_str("db")
            || ns.get_str("coll") != own.get_str("coll")
        {
            return Err(Error::unsupported(
                "query settings require a single hint namespace matching the find command",
            ));
        }
        let indexes = spec
            .get_array("allowedIndexes")
            .map_err(|_| unsupported())?;
        for index in indexes {
            if let Some(spec) = index.as_document() {
                if spec.contains_key("$natural")
                    && (spec.len() != 1 || spec.get_i32("$natural") != Ok(1))
                {
                    return Err(Error::unsupported(
                        "query settings support forward natural scans",
                    ));
                }
            }
        }
        Ok(Arc::new(Filter::from_settings(indexes)?))
    }
}

pub(crate) struct Entry {
    shape: Shape,
    representative: Document,
    settings: Document,
    pub(crate) filter: Option<Arc<Filter>>,
}

impl Entry {
    fn new(shape: Shape, representative: Document, settings: Document) -> Result<Self> {
        if settings.contains_key("reject") && settings.get_bool("reject").is_err() {
            return Err(Error::bad_value("reject must be a boolean"));
        }
        if settings.contains_key("queryFramework")
            && settings.get_str("queryFramework") != Ok("classic")
        {
            return Err(Error::unsupported(
                "only the classic query framework is supported",
            ));
        }
        let filter = settings
            .get("indexHints")
            .map(|v| shape.hints(v))
            .transpose()?;
        if filter.is_none()
            && !settings.contains_key("queryFramework")
            && settings.get_bool("reject") != Ok(true)
        {
            return Err(Error::bad_value("query settings cannot be empty"));
        }
        Ok(Self {
            shape,
            representative,
            settings,
            filter,
        })
    }

    fn row(&self, debug: bool) -> Document {
        let mut row = doc! {"queryShapeHash":&self.shape.id, "representativeQuery":&self.representative, "settings": &self.settings};
        if debug {
            row.insert("debugQueryShape", self.shape.debug.clone());
        }
        row
    }

    pub(crate) fn annotate(&self, reply: &mut Document) {
        reply.insert("queryShapeHash", self.shape.id.clone());
        if let Ok(planner) = reply.get_document_mut("queryPlanner") {
            planner.insert("querySettings", self.settings.clone());
            if self.filter.is_some() {
                planner.insert("indexFilterSet", false);
            }
        }
    }
}

type Rows = BTreeMap<String, Arc<Entry>>;

#[derive(Default)]
pub(crate) struct Catalog {
    writer: Mutex<()>,
    rows: RwLock<Arc<Rows>>,
}

fn internal() -> Error {
    Error::new(1, "InternalError", "invalid query settings catalog")
}

fn update(rows: &mut Rows, name: &str, command: &Document) -> Result<Document> {
    let (id, representative) = match command.get(name) {
        Some(Bson::String(id)) => (id.to_ascii_uppercase(), None),
        Some(Bson::Document(query)) => (Shape::parse(query)?.id, Some(query)),
        _ => return Err(unsupported()),
    };
    if name == "removeQuerySettings" {
        rows.remove(&id);
        return Ok(doc! {"ok":1.0});
    }
    let old = rows.get(&id);
    let query = old
        .map(|entry| &entry.representative)
        .or(representative)
        .ok_or_else(|| {
            Error::bad_value("creating query settings requires a representative query")
        })?;
    let mut settings = old.map(|entry| entry.settings.clone()).unwrap_or_default();
    for (key, value) in command
        .get_document("settings")
        .map_err(|_| unsupported())?
    {
        if matches!(
            key.as_str(),
            Some("reject" | "queryFramework" | "indexHints" | "comment")
        ) {
            settings.insert(key.clone(), value.clone());
        }
    }
    let entry = Entry::new(Shape::parse(query)?, query.clone(), settings)?;
    let mut reply = entry.row(false);
    reply.insert("ok", 1.0);
    rows.insert(id, Arc::new(entry));
    Ok(reply)
}

impl Catalog {
    fn snapshot(&self) -> Result<Arc<Rows>> {
        self.rows.read().map(|s| s.clone()).map_err(|_| internal())
    }

    pub(crate) fn restore(&self, tx: &mut DocumentTransaction<'_>) -> Result<()> {
        let Some(saved) = tx.load_query_settings()? else {
            return Ok(());
        };
        let mut rows = Rows::new();
        for row in saved.get_array("entries").map_err(|_| internal())? {
            let row = row.as_document().ok_or_else(internal)?;
            let query = row
                .get_document("representativeQuery")
                .map_err(|_| internal())?;
            let options = row.get_document("settings").map_err(|_| internal())?;
            let shape = Shape::parse(query)?;
            let id = shape.id.clone();
            let entry = Entry::new(shape, query.clone(), options.clone())?;
            if row.get_str("queryShapeHash") != Ok(&id)
                || rows.insert(id, Arc::new(entry)).is_some()
            {
                return Err(internal());
            }
        }
        *self.rows.write().map_err(|_| internal())? = Arc::new(rows);
        Ok(())
    }

    pub(crate) fn change(
        &self,
        node: &Node,
        store: &Store,
        worker: &mut Worker,
        name: &str,
        command: &Document,
    ) -> Result<Document> {
        if !node.single_voter() {
            return Err(Error::unsupported(
                "query settings require a single voting member",
            ));
        }
        node.check_writable_term()?;
        // Serialize changes without blocking readers during a native commit.
        let _writer = self.writer.lock().map_err(|_| internal())?;
        let mut rows = (*self.snapshot()?).clone();
        let reply = update(&mut rows, name, command)?;
        let entries: Vec<_> = rows.values().map(|e| e.row(false)).collect();
        let bytes = crate::codec::encode(&doc! {"entries": entries})?;
        if bytes.len() > crate::MAX_BSON_BYTES - 256 {
            return Err(Error::new(
                146,
                "ExceededMemoryLimit",
                "query settings exceed the catalog size limit",
            ));
        }
        store.transaction(worker, |tx| {
            node.check_writable_term()?;
            tx.save_query_settings(&bytes)
        })?;
        *self.rows.write().map_err(|_| internal())? = Arc::new(rows);
        Ok(reply)
    }
}

pub(crate) fn lookup(
    store: &Store,
    command: &Document,
    explain: bool,
) -> Result<Option<Arc<Entry>>> {
    let Some(node) = store.replica.get() else {
        return Ok(None);
    };
    let rows = node.query_settings.snapshot()?;
    if rows.is_empty() {
        return Ok(None);
    }
    let Ok(shape) = Shape::parse(command) else {
        return Ok(None);
    };
    let Some(entry) = rows.get(&shape.id) else {
        return Ok(None);
    };
    if !explain && entry.settings.get_bool("reject") == Ok(true) {
        return Err(Error::new(
            411,
            "QueryRejectedBySettings",
            "Query rejected by admin query settings",
        ));
    }
    Ok(Some(entry.clone()))
}

pub(crate) struct Listing {
    rows: std::vec::IntoIter<Arc<Entry>>,
    debug: bool,
}

impl Listing {
    pub(crate) fn open(store: &Store, options: &Document) -> Result<Self> {
        let rows: Vec<_> = match store.replica.get() {
            Some(node) => node.query_settings.snapshot()?.values().cloned().collect(),
            None => Vec::new(),
        };
        Ok(Self {
            rows: rows.into_iter(),
            debug: options.get_bool("showDebugQueryShape") == Ok(true),
        })
    }

    pub(crate) fn next(&mut self) -> Result<Option<Value>> {
        self.rows
            .next()
            .map(|entry| Value::from_document(entry.row(self.debug)))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_retains_namespace_sort_and_operator_but_ignores_numeric_threshold_and_hint() {
        let query =
            doc! {"find":"items","filter":{"x":{"$gt": 2}}, "sort":{"y":1, "_id":1},"$db":"d"};
        let id = Shape::parse(&query).unwrap().id;
        let mut changed = query.clone();
        changed.insert("filter", doc! {"x":{"$gt":3.5}});
        changed.insert("hint", "absent");
        assert_eq!(id, Shape::parse(&changed).unwrap().id);
        for (name, value) in
            doc! {"$db":"other","find":"other","sort":{"x":1,"_id":1},"filter":{"x":{"$gte":2}}}
        {
            let mut changed = query.clone();
            changed.insert(name, value);
            assert_ne!(id, Shape::parse(&changed).unwrap().id);
        }
        changed.insert("projection", doc! {"x":1});
        assert!(Shape::parse(&changed).is_err());
    }

    #[test]
    fn failed_change_retains_snapshot_and_all_other_namespaces() {
        let mut rows = Rows::new();
        let install = |db| doc! {"setQuerySettings":{"distinct":"items","key":"y","query":{"x":{"$gt":1}},"$db":db},"settings":{"reject":true}};
        let first = update(&mut rows, "setQuerySettings", &install("db")).unwrap();
        update(&mut rows, "setQuerySettings", &install("other")).unwrap();
        let id = first.get_str("queryShapeHash").unwrap();
        let original = rows[id].clone();
        let mut request = doc! {"setQuerySettings": id, "settings":{"reject":false}};
        assert!(update(&mut rows, "setQuerySettings", &request).is_err());
        assert!(Arc::ptr_eq(&rows[id], &original));
        request.insert("settings", doc! {"reject":false,"queryFramework":"classic"});
        update(&mut rows, "setQuerySettings", &request).unwrap();
        assert_eq!(rows[id].settings.get_bool("reject"), Ok(false));
        assert_eq!(original.settings.get_bool("reject"), Ok(true));
        update(
            &mut rows,
            "removeQuerySettings",
            &doc! {"removeQuerySettings":id},
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows.values().next().unwrap().representative.get_str("$db"),
            Ok("other")
        );
    }

    #[test]
    fn allowed_indexes_bind_to_namespace_and_control_planner_candidates() {
        let shape =
            Shape::parse(&doc! {"find":"items","filter":{"x":{"$gt":2}},"$db":"db"}).unwrap();
        let hints = |coll| {
            Bson::Document(doc! {"ns":{"db":"db","coll":coll},"allowedIndexes":["by_x", {"y":1}]})
        };
        assert!(shape.hints(&hints("wrong")).is_err());
        let filter = shape.hints(&hints("items")).unwrap();
        assert!(!filter.identifier().unwrap());
        assert!(filter
            .secondary(&doc! {"name":"by_x","key":{"x":1}})
            .unwrap());
        assert!(filter
            .secondary(&doc! {"name":"by_y","key":{"y":1}})
            .unwrap());
        assert!(!filter
            .secondary(&doc! {"name":"by_z","key":{"z":1}})
            .unwrap());
    }
}
