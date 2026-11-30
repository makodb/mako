//! Document commands. Every accepted option has an explicit implementation;
//! unsupported query shapes fail before any document mutation.
use crate::command::{self, validate_api, validate_fields};
use crate::error::{Error, Result};
use crate::storage::Store;
use crate::MAX_WRITE_BATCH_SIZE;
use bson::{doc, Bson, Document};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sto_rocksdb::Worker;

const CURSOR_TTL: Duration = Duration::from_secs(600);
const MAX_CURSORS: usize = 1024;
const MAX_BATCH: usize = 1000;

pub struct Engine {
    store: Arc<Store>,
    cursors: Mutex<Cursors>,
}

struct Cursors {
    next: i64,
    active: HashMap<i64, Cursor>,
}

struct Cursor {
    database: String,
    collection: String,
    after: Option<Vec<u8>>,
    remaining: Option<usize>,
    touched: Instant,
}

impl Engine {
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            store,
            cursors: Mutex::new(Cursors {
                next: 1,
                active: HashMap::new(),
            }),
        })
    }
}

pub struct Context {
    engine: Arc<Engine>,
    worker: Worker,
}

impl Context {
    pub fn new(engine: Arc<Engine>) -> Result<Self> {
        let worker = engine.store.attach_worker()?;
        Ok(Self { engine, worker })
    }

    pub fn execute(&mut self, command: &Document, connection_id: i64) -> Document {
        let name = command.keys().next().map(String::as_str).unwrap_or("");
        if matches!(name, "hello" | "isMaster" | "ismaster" | "ping") {
            return command::execute(command, connection_id);
        }
        validate_api(command)
            .and_then(|()| self.dispatch(command, name))
            .unwrap_or_else(|error| error.response())
    }

    fn dispatch(&mut self, command: &Document, name: &str) -> Result<Document> {
        match name {
            "create" => {
                validate_fields(command, &["create", "writeConcern"])?;
                write_concern(command)?;
                let database = string(command, "$db")?;
                let collection = string(command, "create")?;
                self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.create_collection(database, collection)
                })?;
                Ok(doc! { "ok": 1.0 })
            }
            "insert" => self.insert(command),
            "find" => self.find(command),
            "getMore" => self.get_more(command),
            "killCursors" => self.kill_cursors(command),
            "delete" => self.delete(command),
            _ => Err(Error::new(
                59,
                "CommandNotFound",
                format!("no such command: '{name}'"),
            )),
        }
    }

    fn insert(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &[
                "insert",
                "documents",
                "ordered",
                "writeConcern",
                "bypassDocumentValidation",
            ],
        )?;
        write_concern(command)?;
        if boolean(command, "bypassDocumentValidation", false)? {
            return Err(Error::unsupported(
                "bypassDocumentValidation is not implemented",
            ));
        }
        let ordered = boolean(command, "ordered", true)?;
        let database = string(command, "$db")?;
        let collection = string(command, "insert")?;
        let documents = document_batch(command, "documents")?;
        let mut inserted = 0;
        let mut errors = Vec::new();
        for (index, document) in documents.into_iter().enumerate() {
            match self.engine.store.transaction(&mut self.worker, |tx| {
                tx.insert(database, collection, document)
            }) {
                Ok(_) => inserted += 1,
                Err(error) => {
                    errors.push(write_error(index, error));
                    if ordered {
                        break;
                    }
                }
            }
        }
        Ok(write_response(inserted, errors))
    }

    fn delete(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["delete", "deletes", "ordered", "writeConcern"])?;
        write_concern(command)?;
        let ordered = boolean(command, "ordered", true)?;
        let database = string(command, "$db")?;
        let collection = string(command, "delete")?;
        let deletes = document_batch(command, "deletes")?;
        let mut removed = 0;
        let mut errors = Vec::new();
        for (index, deletion) in deletes.into_iter().enumerate() {
            let operation = (|| {
                for field in deletion.keys() {
                    if !matches!(field.as_str(), "q" | "limit") {
                        return Err(Error::unsupported(format!("delete option {field}")));
                    }
                }
                if !matches!(integer(deletion, "limit", None)?, 0 | 1) {
                    return Err(Error::bad_value("delete limit must be 0 or 1"));
                }
                let query = deletion
                    .get_document("q")
                    .map_err(|_| type_error("q", "object"))?;
                let id = point_filter(query)?.ok_or_else(|| {
                    Error::unsupported("delete currently requires equality on _id")
                })?;
                self.engine
                    .store
                    .transaction(&mut self.worker, |tx| tx.delete(database, collection, id))
            })();
            match operation {
                Ok(existed) => removed += i32::from(existed),
                Err(error) => {
                    errors.push(write_error(index, error));
                    if ordered {
                        break;
                    }
                }
            }
        }
        Ok(write_response(removed, errors))
    }

    fn find(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &["find", "filter", "limit", "batchSize", "singleBatch"],
        )?;
        let database = string(command, "$db")?;
        let collection = string(command, "find")?;
        let empty = Document::new();
        let filter = match command.get("filter") {
            Some(Bson::Document(filter)) => filter,
            None => &empty,
            _ => return Err(type_error("filter", "object")),
        };
        let limit = nonnegative(command, "limit", 0)?;
        let batch_size = nonnegative(command, "batchSize", 101)?.min(MAX_BATCH);
        let single_batch = boolean(command, "singleBatch", false)?;
        if let Some(id) = point_filter(filter)? {
            if batch_size == 0 {
                return Err(Error::unsupported(
                    "zero-size point-query batches are not implemented",
                ));
            }
            let document = self
                .engine
                .store
                .transaction(&mut self.worker, |tx| tx.get(database, collection, id))?;
            return Ok(cursor_response(
                database,
                collection,
                0,
                "firstBatch",
                document.into_iter().collect(),
            ));
        }
        let mut cursor = Cursor {
            database: database.into(),
            collection: collection.into(),
            after: None,
            remaining: (limit > 0).then_some(limit),
            touched: Instant::now(),
        };
        let (batch, more) = self.page(&mut cursor, batch_size)?;
        let id = if more && !single_batch {
            let mut cursors = self
                .engine
                .cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
            cursors
                .active
                .retain(|_, cursor| cursor.touched.elapsed() < CURSOR_TTL);
            if cursors.active.len() >= MAX_CURSORS {
                return Err(Error::new(
                    125,
                    "ExceededMemoryLimit",
                    "too many active cursors",
                ));
            }
            let id = cursors.next;
            cursors.next = id
                .checked_add(1)
                .ok_or_else(|| Error::new(1, "InternalError", "cursor identifiers exhausted"))?;
            cursors.active.insert(id, cursor);
            id
        } else {
            0
        };
        Ok(cursor_response(
            database,
            collection,
            id,
            "firstBatch",
            batch,
        ))
    }

    fn page(&mut self, cursor: &mut Cursor, batch_size: usize) -> Result<(Vec<Document>, bool)> {
        let size = cursor
            .remaining
            .map_or(batch_size, |remaining| remaining.min(batch_size));
        if size == 0 {
            return Ok((Vec::new(), cursor.remaining != Some(0)));
        }
        let scanned = self.engine.store.transaction(&mut self.worker, |tx| {
            tx.scan_batch(
                &cursor.database,
                &cursor.collection,
                cursor.after.as_deref(),
                size,
            )
        })?;
        let mut batch = Vec::with_capacity(scanned.rows.len());
        for (key, document) in scanned.rows {
            cursor.after = Some(key);
            batch.push(document);
        }
        if let Some(remaining) = &mut cursor.remaining {
            *remaining -= batch.len();
        }
        cursor.touched = Instant::now();
        Ok((batch, scanned.has_more && cursor.remaining != Some(0)))
    }

    fn get_more(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["getMore", "collection", "batchSize"])?;
        let database = string(command, "$db")?;
        let collection = string(command, "collection")?;
        let id = integer(command, "getMore", None)?;
        let batch_size = nonnegative(command, "batchSize", MAX_BATCH)?.min(MAX_BATCH);
        if batch_size == 0 {
            return Err(Error::bad_value("getMore batchSize must be positive"));
        }
        let engine = Arc::clone(&self.engine);
        let mut cursors = engine
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        cursors
            .active
            .retain(|_, cursor| cursor.touched.elapsed() < CURSOR_TTL);
        let cursor = cursors
            .active
            .get_mut(&id)
            .filter(|cursor| cursor.database == database && cursor.collection == collection)
            .ok_or_else(|| Error::new(43, "CursorNotFound", format!("cursor id {id} not found")))?;
        let (batch, more) = self.page(cursor, batch_size)?;
        if !more {
            cursors.active.remove(&id);
        }
        Ok(cursor_response(
            database,
            collection,
            if more { id } else { 0 },
            "nextBatch",
            batch,
        ))
    }

    fn kill_cursors(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["killCursors", "cursors"])?;
        let database = string(command, "$db")?;
        let collection = string(command, "killCursors")?;
        let ids = command
            .get_array("cursors")
            .map_err(|_| type_error("cursors", "array"))?;
        let ids: Vec<i64> = ids
            .iter()
            .map(|id| match id {
                Bson::Int64(id) => Ok(*id),
                _ => Err(type_error("cursor id", "long")),
            })
            .collect::<Result<_>>()?;
        let mut cursors = self
            .engine
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        let mut killed = Vec::new();
        let mut missing = Vec::new();
        for id in ids {
            if cursors.active.get(&id).is_some_and(|cursor| {
                cursor.database == database && cursor.collection == collection
            }) {
                cursors.active.remove(&id);
                killed.push(Bson::Int64(id));
            } else {
                missing.push(Bson::Int64(id));
            }
        }
        Ok(
            doc! { "ok": 1.0, "cursorsKilled": killed, "cursorsNotFound": missing, "cursorsAlive": [], "cursorsUnknown": [] },
        )
    }
}

fn point_filter(filter: &Document) -> Result<Option<&Bson>> {
    if filter.is_empty() {
        return Ok(None);
    }
    if filter.len() == 1 {
        if let Some(id) = filter.get("_id") {
            if let Bson::Document(expression) = id {
                // DBRef objects are literal values even though their fields
                // start with '$'. Query expressions need explicit dispatch.
                let is_dbref = expression.contains_key("$ref") && expression.contains_key("$id");
                if !is_dbref
                    && expression
                        .keys()
                        .next()
                        .is_some_and(|name| name.starts_with('$'))
                {
                    if expression.len() == 1 && expression.contains_key("$eq") {
                        return Ok(expression.get("$eq"));
                    }
                    return Err(Error::unsupported(
                        "this _id query operator is not implemented",
                    ));
                }
            }
            if matches!(id, Bson::RegularExpression(_)) {
                return Err(Error::unsupported(
                    "regular expression queries are not implemented",
                ));
            }
            return Ok(Some(id));
        }
    }
    Err(Error::unsupported(
        "query predicates beyond _id equality are not implemented",
    ))
}

fn string<'a>(document: &'a Document, field: &str) -> Result<&'a str> {
    document
        .get_str(field)
        .map_err(|_| type_error(field, "string"))
}

fn boolean(document: &Document, field: &str, default: bool) -> Result<bool> {
    match document.get(field) {
        None => Ok(default),
        Some(Bson::Boolean(value)) => Ok(*value),
        _ => Err(type_error(field, "boolean")),
    }
}

fn integer(document: &Document, field: &str, default: Option<i64>) -> Result<i64> {
    match document.get(field) {
        Some(Bson::Int32(value)) => Ok(i64::from(*value)),
        Some(Bson::Int64(value)) => Ok(*value),
        None if default.is_some() => Ok(default.unwrap()),
        _ => Err(type_error(field, "integer")),
    }
}

fn nonnegative(document: &Document, field: &str, default: usize) -> Result<usize> {
    let value = integer(document, field, Some(default as i64))?;
    usize::try_from(value).map_err(|_| Error::bad_value(format!("{field} must be nonnegative")))
}

fn type_error(field: &str, kind: &str) -> Error {
    Error::new(14, "TypeMismatch", format!("{field} must be a {kind}"))
}

fn document_batch<'a>(document: &'a Document, field: &str) -> Result<Vec<&'a Document>> {
    let values = document
        .get_array(field)
        .map_err(|_| type_error(field, "array"))?;
    if values.is_empty() || values.len() > MAX_WRITE_BATCH_SIZE {
        return Err(Error::bad_value("invalid write batch length"));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_document()
                .ok_or_else(|| type_error(field, "array of objects"))
        })
        .collect()
}

fn write_concern(command: &Document) -> Result<()> {
    let Some(value) = command.get("writeConcern") else {
        return Ok(());
    };
    let concern = value
        .as_document()
        .ok_or_else(|| type_error("writeConcern", "object"))?;
    for (key, value) in concern {
        match (key.as_str(), value) {
            ("w", Bson::Int32(0 | 1) | Bson::Int64(0 | 1))
            | ("j", Bson::Boolean(_))
            | ("wtimeout", Bson::Int32(0) | Bson::Int64(0)) => (),
            _ => {
                return Err(Error::unsupported(
                    "this writeConcern is not implemented by the local storage adapter",
                ))
            }
        }
    }
    Ok(())
}

fn write_error(index: usize, error: Error) -> Document {
    doc! { "index": index as i32, "code": error.code, "errmsg": error.message }
}

fn write_response(count: i32, errors: Vec<Document>) -> Document {
    let mut response = doc! { "ok": 1.0, "n": count };
    if !errors.is_empty() {
        response.insert("writeErrors", errors);
    }
    response
}

fn cursor_response(
    database: &str,
    collection: &str,
    id: i64,
    batch_field: &str,
    batch: Vec<Document>,
) -> Document {
    let mut cursor = doc! { "id": id, "ns": format!("{database}.{collection}") };
    cursor.insert(batch_field, batch);
    doc! { "ok": 1.0, "cursor": cursor }
}
