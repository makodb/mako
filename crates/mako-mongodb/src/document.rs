//! Document commands. Every accepted option has an explicit implementation;
//! unsupported query shapes fail before any document mutation.
use crate::catalog::Snapshot;
use crate::command::{self, validate_api, validate_fields};
use crate::error::{Error, Result};
use crate::hint::{Hint, ScanOrder};
use crate::projection::Projection;
use crate::query::Query;
use crate::sort::{Sort, Sorted, Sorter};
use crate::storage::{DocumentTransaction, Store};
use crate::update::Update;
use crate::MAX_WRITE_BATCH_SIZE;
use bson::{doc, Bson, Document};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sto_rocksdb::Worker;

const CURSOR_TTL: Duration = Duration::from_secs(600);

#[path = "bulk_write.rs"]
mod bulk_write;

pub struct Engine {
    store: Arc<Store>,
    cursors: Mutex<Cursors>,
}

struct Cursors {
    active: HashMap<i64, Cursor>,
}

struct Cursor {
    database: String,
    collection: String,
    api: command::ApiParameters,
    generation: Option<[u8; 12]>,
    source: CursorSource,
    remaining: Option<usize>,
    skip: usize,
    touched: Instant,
}

enum CursorSource {
    Aggregate(Box<crate::aggregate::Pipeline>),
    Secondary(Box<crate::secondary_scan::Cursor>),
    Trial(Box<crate::plan_trial::Executor>),
    Data {
        query: Query,
        projection: Box<Projection>,
        after: Option<Vec<u8>>,
        pending: Option<crate::storage::BufferedRow>,
        sort: Option<Box<Sort>>,
        allow_disk: bool,
        order: ScanOrder,
        bounds: Option<Arc<crate::index_bounds::Bounds>>,
        branches: Option<crate::index_branches::Cursor>,
        plan_eof: bool,
        disable_point: bool,
    },
    Sorted {
        rows: Sorted,
        projection: Box<Projection>,
        query: Query,
        filter: bool,
        defer_limit_eof: bool,
    },
    Catalog {
        snapshot: Snapshot,
    },
}

impl Cursor {
    fn diagnostic_query(&self) -> &Query {
        match &self.source {
            CursorSource::Data { query, .. } | CursorSource::Sorted { query, .. } => query,
            CursorSource::Secondary(source) => source.diagnostic_query(),
            CursorSource::Trial(source) => source.diagnostic_query(),
            _ => unreachable!("find diagnostic requires a find cursor"),
        }
    }

    fn data_page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        batch_size: usize,
        first: bool,
    ) -> Result<(Vec<Document>, bool)> {
        if let CursorSource::Aggregate(pipeline) = &mut self.source {
            return pipeline
                .page(
                    tx,
                    &self.database,
                    &self.collection,
                    self.generation,
                    batch_size,
                )
                .map_err(|error| {
                    error.with_executor_context(if first {
                        "PlanExecutor error during aggregation"
                    } else {
                        "Executor error during getMore"
                    })
                });
        }
        if tx.collection_generation(&self.database, &self.collection)? != self.generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        if self.generation.is_none() {
            return Ok((Vec::new(), false));
        }
        self.find_page(tx, batch_size, first).map_err(|error| {
            if first {
                error.with_executor_context(&format!(
                    "Executor error during find command: {}.{}",
                    self.database, self.collection
                ))
            } else {
                error.with_executor_context("Executor error during getMore")
            }
        })
    }

    fn find_page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        batch_size: usize,
        first: bool,
    ) -> Result<(Vec<Document>, bool)> {
        if let CursorSource::Secondary(source) = &mut self.source {
            return source.page(
                tx,
                &self.database,
                &self.collection,
                batch_size,
                first,
                &mut self.skip,
                &mut self.remaining,
            );
        }
        if let CursorSource::Trial(executor) = &mut self.source {
            return executor.page(
                tx,
                &self.database,
                &self.collection,
                batch_size,
                crate::cursor_batch::Budget::find(first),
            );
        }
        if matches!(&self.source, CursorSource::Data { plan_eof: true, .. }) {
            return Ok((Vec::new(), false));
        }
        if let CursorSource::Data {
            sort: Some(sort), ..
        } = &self.source
        {
            sort.validate_collection()
                .map_err(Error::before_execution)?;
        }
        let size = self
            .remaining
            .map_or(batch_size, |remaining| remaining.min(batch_size));
        if size == 0 {
            return Ok((Vec::new(), self.remaining != Some(0)));
        }
        if let CursorSource::Data {
            sort,
            query,
            projection,
            allow_disk,
            order,
            bounds,
            branches,
            disable_point,
            ..
        } = &mut self.source
        {
            if let Some(sort) = sort.take() {
                // An identifier-ordered plan evaluates expressions as rows
                // are consumed. Retain full rows until that deferred filter.
                let filter = sort.sorts_identifier() && query.uses_expression() && !*disable_point;
                let defer_limit_eof = !sort.sorts_identifier() || *disable_point;
                let top = self
                    .remaining
                    .and_then(|limit| limit.checked_add(self.skip))
                    .filter(|_| !filter);
                let mut sorter = Sorter::new(*sort, *allow_disk, top);
                let all = Query::parse(&Document::new())?;
                let full = Projection::parse(&Document::new())?;
                tx.sort_documents(
                    &self.database,
                    &self.collection,
                    if filter { &all } else { query },
                    if filter { &full } else { projection },
                    crate::storage::Scan {
                        order: *order,
                        bounds: bounds.as_deref(),
                        branches: branches.as_mut(),
                    },
                    &mut sorter,
                )?;
                let rows = sorter.finish()?;
                let projection =
                    std::mem::replace(projection, Box::new(Projection::parse(&Document::new())?));
                let query = std::mem::replace(query, Query::parse(&Document::new())?);
                self.source = CursorSource::Sorted {
                    rows,
                    projection,
                    query,
                    filter,
                    defer_limit_eof,
                };
            }
        }
        if let CursorSource::Sorted {
            rows,
            projection,
            query,
            filter,
            defer_limit_eof,
        } = &mut self.source
        {
            let (batch, more) = rows.page_filtered(
                size,
                &mut self.skip,
                projection,
                query,
                *filter,
                crate::cursor_batch::Budget::find(first),
            )?;
            if let Some(remaining) = &mut self.remaining {
                *remaining -= batch.len();
            }
            // A blocking sort absorbs the limit and discovers exhaustion on
            // the next pull. Identifier index plans retain a separate limit
            // stage that can report EOF immediately after the last result.
            let more = more
                && (self.remaining != Some(0) || (*defer_limit_eof && batch.len() == batch_size));
            return Ok((batch, more));
        }
        let CursorSource::Data {
            query,
            projection,
            after,
            pending,
            order,
            bounds,
            branches,
            disable_point,
            ..
        } = &mut self.source
        else {
            unreachable!()
        };
        if let Some(id) = query.point_id().filter(|_| !*disable_point) {
            if self.skip != 0 {
                return Ok((Vec::new(), false));
            }
            let batch = tx
                .get(&self.database, &self.collection, id)?
                .into_iter()
                .map(|document| projection.apply(document, query))
                .collect::<Result<Vec<_>>>()?;
            let more = (!query.literal_id || query.fast_point_id().is_none())
                && batch.len() == size
                && self.remaining != Some(batch.len());
            // The unique point lookup is consumed. Explicit equality uses an
            // ordinary plan that may need one more pull to report this EOF.
            self.remaining = Some(0);
            return Ok((batch, more));
        }
        let matched_in_branches = branches.is_some();
        let (scanned, next) = tx.scan_batch_with(
            &self.database,
            &self.collection,
            after.as_deref(),
            crate::storage::CursorScan {
                limit: size,
                budget: crate::cursor_batch::Budget::find(first),
                pending: pending.take(),
                identifier: order.identifier(),
                bounds: bounds.clone(),
                branches: branches.as_mut(),
            },
            order.reverse(),
            |document| {
                if !matched_in_branches && !query.matches(&document)? {
                    return Ok(None);
                }
                if self.skip != 0 {
                    self.skip -= 1;
                    return Ok(None);
                }
                projection.apply(document, query).map(Some)
            },
        )?;
        *pending = next;
        let mut batch = Vec::with_capacity(scanned.rows.len());
        for (key, document) in scanned.rows {
            *after = Some(key);
            batch.push(document);
        }
        if let Some(remaining) = &mut self.remaining {
            *remaining -= batch.len();
        }
        let more = (batch.len() == size || scanned.has_more) && self.remaining != Some(0);
        Ok((batch, more))
    }
}

impl Engine {
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            store,
            cursors: Mutex::new(Cursors {
                active: HashMap::new(),
            }),
        })
    }

    pub(crate) fn maintain(&self, shutdown: &AtomicBool) -> Result<()> {
        let mut worker = self.store.attach_worker()?;
        while !shutdown.load(Ordering::Acquire) {
            self.cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
                .active
                .retain(|_, cursor| cursor.touched.elapsed() < CURSOR_TTL);
            let reclaimed = self.store.reclaim_batch(&mut worker)?;
            std::thread::sleep(Duration::from_millis(if reclaimed { 1 } else { 50 }));
        }
        Ok(())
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
        let help = if matches!(name, "distinct" | "findAndModify" | "findandmodify") {
            crate::distinct::help_requested(command)
        } else if matches!(name, "planCacheClear" | "count") {
            crate::plan_cache_clear::help_requested(command)
        } else {
            Ok(false)
        };
        help.and_then(|help| {
            validate_api(command)?;
            if help {
                if matches!(name, "findAndModify" | "findandmodify") {
                    return Ok(crate::find_modify::help());
                }
                if name == "distinct" {
                    return Ok(doc! {"help": "help for: distinct { distinct : 'collection name' , key : 'a.b' , query : {} }", "ok": 1.0});
                }
                let help = if name == "count" {
                    "help for: count count objects in collection"
                } else {
                    "help for: planCacheClear Drops one or all plan cache entries in a collection."
                };
                return Ok(doc! { "ok": 1.0, "help": help });
            }
            self.dispatch(command, name)
        })
        .unwrap_or_else(|error| error.response())
    }

    fn dispatch(&mut self, command: &Document, name: &str) -> Result<Document> {
        match name {
            "bulkWrite" => self.bulk_write(command),
            "findAndModify" | "findandmodify" => self.find_modify(command),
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
            "update" => self.update(command),
            "find" => self.find(command),
            "count" => self.count(command),
            "distinct" => self.distinct(command),
            "aggregate" => self.aggregate(command),
            "getMore" => self.get_more(command),
            "killCursors" => self.kill_cursors(command),
            "delete" => self.delete(command),
            "listCollections" => self.list_collections(command),
            "listIndexes" => self.list_indexes(command),
            "createIndexes" => {
                let request = crate::index_command::Create::parse(command)?;
                self.engine.store.create_indexes(
                    &mut self.worker,
                    string(command, "$db")?,
                    &request.collection,
                    &request.specs,
                )
            }
            "dropIndexes" => {
                let request = crate::index_command::Drop::parse(command)?;
                self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.drop_indexes(
                        string(command, "$db")?,
                        &request.collection,
                        &request.selection,
                    )
                })?
            }
            "planCacheClear" => self.clear_plan_cache(command),
            "drop" => self.drop_collection(command),
            "dropDatabase" => self.drop_database(command),
            "renameCollection" => self.rename_collection(command),
            _ => Err(Error::new(
                59,
                "CommandNotFound",
                format!("no such command: '{name}'"),
            )),
        }
    }

    fn distinct(&mut self, command: &Document) -> Result<Document> {
        let target = crate::distinct::target(command)?;
        let database = string(command, "$db")?;
        let context = self.engine.store.expression_context().for_query();
        let values = self.engine.store.transaction(&mut self.worker, |tx| {
            let collection = tx
                .resolve_collection_name(database, &target)
                .map_err(|error| {
                    if error.code == 26 {
                        if let crate::index_catalog::Target::Uuid(uuid) = &target {
                            return Error::new(
                                26,
                                "NamespaceNotFound",
                                format!("Unable to resolve {uuid}"),
                            );
                        }
                    }
                    error
                })?;
            let request = crate::distinct::Request::parse(command, &context)?;
            request.execute(tx, database, collection.as_deref())
        })?;
        Ok(doc! {"values": values, "ok": 1.0})
    }

    fn count(&mut self, command: &Document) -> Result<Document> {
        let target = crate::count::target(command)?;
        let database = string(command, "$db")?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .for_query();
        let count = self.engine.store.transaction(&mut self.worker, |tx| {
            let collection = tx.resolve_collection_name(database, &target)?;
            let request = crate::count::Request::parse(command, &context)?;
            request.execute(tx, database, collection.as_deref())
        })?;
        let count = i64::try_from(count)
            .map_err(|_| Error::new(15, "Overflow", "count exceeds signed 64-bit range"))?;
        let count = i32::try_from(count)
            .map(Bson::Int32)
            .unwrap_or(Bson::Int64(count));
        Ok(doc! {"n": count, "ok": 1.0})
    }

    fn clear_plan_cache(&mut self, command: &Document) -> Result<Document> {
        use crate::plan_cache_clear::{Request, Selection};
        let request = Request::parse(command)?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .for_query();
        self.engine.store.transaction(&mut self.worker, |tx| {
            let Some(namespace) = tx.plan_cache_namespace(request.database, request.collection)?
            else {
                return Ok(());
            };
            // Collection lookup precedes shape parsing. The transaction gate
            // serializes clearing with catalog changes and plan selection.
            match Selection::parse(command, &context)? {
                Selection::All => tx.plan_cache()?.clear(&namespace, None),
                Selection::Shape(key) => tx.plan_cache()?.clear(&namespace, Some(&key)),
                Selection::Uncached => (),
            }
            Ok(())
        })?;
        Ok(doc! { "ok": 1.0 })
    }

    fn drop_database(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["dropDatabase", "writeConcern"])?;
        write_concern(command)?;
        drop_database_parameter(command.get("dropDatabase"))?;
        let database = string(command, "$db")?;
        if database == "admin" {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "dropping the admin database is prohibited",
            ));
        }
        self.engine
            .store
            .transaction(&mut self.worker, |tx| tx.drop_database(database))?;
        Ok(doc! { "ok": 1.0 })
    }

    fn drop_collection(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["drop", "writeConcern"])?;
        write_concern(command)?;
        let database = string(command, "$db")?;
        let collection = string(command, "drop")?;
        let indexes = self.engine.store.transaction(&mut self.worker, |tx| {
            tx.drop_collection_index_count(database, collection)
        })?;
        Ok(if let Some(indexes) = indexes {
            doc! { "ok": 1.0, "nIndexesWas": indexes as i32, "ns": format!("{database}.{collection}") }
        } else {
            doc! { "ok": 1.0 }
        })
    }

    fn rename_collection(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &["renameCollection", "to", "dropTarget", "writeConcern"],
        )?;
        write_concern(command)?;
        if string(command, "$db")? != "admin" {
            return Err(Error::new(
                13,
                "Unauthorized",
                "renameCollection may only run against the admin database",
            ));
        }
        let source = split_namespace(string(command, "renameCollection")?)?;
        let target = split_namespace(string(command, "to")?)?;
        let drop_target = boolean(command, "dropTarget", false)?;
        self.engine.store.transaction(&mut self.worker, |tx| {
            tx.rename_collection(source, target, drop_target)
        })?;
        Ok(doc! { "ok": 1.0 })
    }

    fn list_collections(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &[
                "listCollections",
                "filter",
                "nameOnly",
                "authorizedCollections",
                "cursor",
            ],
        )?;
        let database = string(command, "$db")?;
        let name_only = boolean(command, "nameOnly", false)?;
        boolean(command, "authorizedCollections", false)?;
        let empty = Document::new();
        let filter = match command.get("filter") {
            None => &empty,
            Some(Bson::Document(value)) => value,
            _ => return Err(type_error("filter", "object")),
        };
        let batch_size = match command.get("cursor") {
            None | Some(Bson::Null | Bson::Undefined) => usize::MAX,
            Some(Bson::Document(options)) => cursor_batch_size(options, usize::MAX)?,
            _ => return Err(type_error("cursor", "object")),
        };
        let snapshot = self.engine.store.transaction(&mut self.worker, |tx| {
            tx.list_collections(database, filter, name_only)
        })?;
        let mut cursor = Cursor {
            database: database.into(),
            collection: "$cmd.listCollections".into(),
            api: command::ApiParameters::from_validated(command),
            generation: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            touched: Instant::now(),
        };
        let (batch, more) = self.page(&mut cursor, batch_size)?;
        self.first_batch(cursor, batch, more)
    }

    fn list_indexes(&mut self, command: &Document) -> Result<Document> {
        let request = crate::index_catalog::Request::parse(command)?;
        let database = string(command, "$db")?;
        let (collection, snapshot) = self.engine.store.transaction(&mut self.worker, |tx| {
            tx.list_indexes(database, &request.target, request.build_info)
        })?;
        let mut cursor = Cursor {
            database: database.into(),
            collection,
            api: command::ApiParameters::from_validated(command),
            generation: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            touched: Instant::now(),
        };
        let (batch, more) = self.page(&mut cursor, request.batch_size)?;
        self.first_batch(cursor, batch, more)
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
                "bypassEmptyTsReplacement",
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
        let bypass = empty_timestamp_bypass(command)?;
        let mut inserted = 0;
        let mut errors = Vec::new();
        let mut documents = documents.into_iter().enumerate().peekable();
        while documents.peek().is_some() {
            let mut group = Vec::new();
            let mut bytes = 0;
            let mut preparation_error = None;
            for (index, document) in documents.by_ref() {
                match self.engine.store.prepare_insert(document, bypass) {
                    Ok(prepared) => {
                        bytes += prepared.bytes;
                        group.push((index, prepared));
                    }
                    Err(error) => {
                        preparation_error = Some((index, error));
                        break;
                    }
                }
                if group.len() >= crate::insert::GROUP_DOCUMENTS
                    || bytes >= crate::insert::GROUP_BYTES
                {
                    break;
                }
            }
            for (index, prepared) in group {
                match self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.insert_prepared(database, collection, &prepared)
                }) {
                    Ok(_) => inserted += 1,
                    Err(error) => {
                        errors.push(write_error(index, error, errors.len()));
                        if ordered {
                            return write_response(inserted, errors);
                        }
                    }
                }
            }
            if let Some((index, error)) = preparation_error {
                errors.push(write_error(index, error, errors.len()));
                if ordered {
                    break;
                }
            }
        }
        write_response(inserted, errors)
    }

    fn find_modify(&mut self, command: &Document) -> Result<Document> {
        let request = crate::find_modify::Request::parse(command)?;
        if request.upsert {
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_collection(request.database, request.collection)
            })?;
        }
        let mut prepared = request.prepare(&self.engine.store)?;
        let applied = self
            .engine
            .store
            .transaction(&mut self.worker, |tx| prepared.execute(tx))?;
        prepared.finish(applied)
    }

    fn update(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &[
                "update",
                "updates",
                "let",
                "ordered",
                "writeConcern",
                "bypassDocumentValidation",
                "bypassEmptyTsReplacement",
            ],
        )?;
        let bypass = empty_timestamp_bypass(command)?;
        write_concern(command)?;
        if boolean(command, "bypassDocumentValidation", false)? {
            return Err(Error::unsupported(
                "document validation bypass is not implemented",
            ));
        }
        let ordered = boolean(command, "ordered", true)?;
        let database = string(command, "$db")?;
        let collection = string(command, "update")?;
        if !command.contains_key("updates") {
            return Err(Error::new(
                40414,
                "IDLFailedToParse",
                "update requires updates",
            ));
        }
        if command
            .get_array("updates")
            .is_ok_and(|values| values.is_empty() || values.len() > MAX_WRITE_BATCH_SIZE)
        {
            return Err(Error::new(
                16,
                "InvalidLength",
                "invalid update batch length",
            ));
        }
        let updates = document_batch(command, "updates")?;
        let empty = Document::new();
        let variables = match command.get("let") {
            None | Some(Bson::Null | Bson::Undefined) => &empty,
            Some(Bson::Document(variables)) => variables,
            Some(value) => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "BSON field 'update.let' is the wrong type '{}', expected type 'object'",
                        crate::command::bson_type_name(value)
                    ),
                ))
            }
        };
        // Validate the entire statement envelope before any writes. Query and
        // update semantics are parsed per statement and reported as writeErrors.
        for statement in &updates {
            for name in statement.keys() {
                if !matches!(
                    name.as_str(),
                    "q" | "u"
                        | "multi"
                        | "upsert"
                        | "collation"
                        | "arrayFilters"
                        | "hint"
                        | "sort"
                        | "c"
                ) {
                    return Err(Error::new(
                        40415,
                        "IDLUnknownField",
                        format!("unknown update statement field {name}"),
                    ));
                }
            }
            for name in ["q", "u"] {
                if !statement.contains_key(name) {
                    return Err(Error::new(
                        40414,
                        "IDLFailedToParse",
                        format!("update statement requires {name}"),
                    ));
                }
            }
            statement
                .get_document("q")
                .map_err(|_| type_error("q", "object"))?;
            if !matches!(statement["u"], Bson::Document(_) | Bson::Array(_)) {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "update must be a document or pipeline",
                ));
            }
            if let Bson::Array(values) = &statement["u"] {
                if values
                    .iter()
                    .any(|value| !matches!(value, Bson::Document(_)))
                {
                    return Err(type_error("pipeline stage", "object"));
                }
            }
            update_flag(statement, "multi")?;
            update_flag(statement, "upsert")?;
            if let Some(filters) = statement
                .get("arrayFilters")
                .filter(|value| !matches!(value, Bson::Null))
            {
                let filters = filters
                    .as_array()
                    .ok_or_else(|| type_error("arrayFilters", "array"))?;
                if filters
                    .iter()
                    .any(|filter| !matches!(filter, Bson::Document(_) | Bson::Null))
                {
                    return Err(type_error("arrayFilters element", "object"));
                }
            }
        }
        let mut count = 0;
        let mut modified = 0i64;
        // The reference reports malformed stage names/shapes as command errors
        // after batch execution, even when ordered execution stopped earlier.
        let pipeline_error = updates.iter().find_map(|statement| {
            statement.get_array("u").ok().and_then(|stages| {
                crate::update_pipeline::Pipeline::validate_envelope(stages).err()
            })
        });
        let mut errors = Vec::new();
        let mut inserted = Vec::new();
        // All statements share command-level expression constants. Timestamp
        // generation during an earlier statement must not change this snapshot.
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        for (index, statement) in updates.into_iter().enumerate() {
            let operation = (|| {
                for name in ["collation", "hint", "sort", "c"] {
                    if statement.contains_key(name) {
                        return Err(Error::unsupported(format!(
                            "update option {name} is not implemented"
                        )));
                    }
                }
                let multi = update_flag(statement, "multi")?;
                let upsert = update_flag(statement, "upsert")?;
                if upsert {
                    // Collection creation precedes per-statement update/query
                    // parsing and survives a later parse or execution failure.
                    self.engine.store.transaction(&mut self.worker, |tx| {
                        tx.create_collection(database, collection)
                    })?;
                }
                let filters = statement
                    .get_array("arrayFilters")
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let context = context.clone().bind_let(variables)?;
                let mut update =
                    Update::parse_with_context(&statement["u"], multi, filters, &context)?;
                // Replacement timestamps are generated once after update parsing,
                // even if query parsing fails or no document matches.
                if !bypass {
                    self.engine.store.prepare_replacement(&mut update)?;
                }
                let mut query = Query::parse_with_context(
                    statement.get_document("q").unwrap(),
                    &context.for_query(),
                    upsert,
                )
                .map_err(|mut error| {
                    if error.code == 224 && upsert {
                        error.message =
                            b"$expr is not allowed in the query predicate for an upsert".to_vec();
                    }
                    error
                })?;
                query.normalize();
                if query.uses_expression() {
                    query.prepare_expression_constants(query.identifier_bounds()?.is_some());
                }
                let mut continuation = None;
                let mut matched = 0i64;
                let mut changed = 0i64;
                loop {
                    let result = self.engine.store.transaction(&mut self.worker, |tx| {
                        tx.update_next(
                            database,
                            collection,
                            continuation.as_ref(),
                            &query,
                            &update,
                            upsert && matched == 0,
                        )
                    })?;
                    let Some(step) = result else {
                        break;
                    };
                    if let Some(id) = step.inserted {
                        return Ok((1, 0, Some(id)));
                    }
                    matched += 1;
                    changed += i64::from(step.modified);
                    continuation = step.continuation;
                    if !multi {
                        break;
                    }
                }
                Ok((matched, changed, None))
            })();
            match operation {
                Ok((matched, changed, id)) => {
                    count += matched;
                    modified += changed;
                    if let Some(id) = id {
                        inserted.push(doc! { "index": index as i32, "_id": id });
                    }
                }
                Err(error) => {
                    errors.push(write_error(index, error, errors.len()));
                    if ordered {
                        break;
                    }
                }
            }
        }
        if let Some(error) = pipeline_error {
            return Err(error);
        }
        let mut response = write_response(count, errors)?;
        response.insert(
            "nModified",
            i32::try_from(modified)
                .map(Bson::Int32)
                .unwrap_or(Bson::Int64(modified)),
        );
        if !inserted.is_empty() {
            response.insert("upserted", inserted);
        }
        Ok(response)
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
                let limit = integer(deletion, "limit", None)?;
                if !matches!(limit, 0 | 1) {
                    return Err(Error::bad_value("delete limit must be 0 or 1"));
                }
                let query = deletion
                    .get_document("q")
                    .map_err(|_| type_error("q", "object"))?;
                let mut query = Query::parse_unoptimized(
                    query,
                    &self
                        .engine
                        .store
                        .expression_context()
                        .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
                        .for_query(),
                )?;
                query.optimize()?;
                let generation = self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.collection_generation(database, collection)
                })?;
                let mut cursor = crate::storage::DeleteCursor::new(query, generation, limit == 1)?;
                let mut count = 0;
                loop {
                    let progress = self.engine.store.transaction(&mut self.worker, |tx| {
                        cursor.advance(tx, database, collection)
                    })?;
                    count += progress.deleted as i64;
                    if progress.done {
                        break;
                    }
                    std::thread::yield_now();
                }
                Ok(count)
            })();
            match operation {
                Ok(count) => removed += count,
                Err(error) => {
                    errors.push(write_error(index, error, errors.len()));
                    if ordered {
                        break;
                    }
                }
            }
        }
        write_response(removed, errors)
    }

    fn aggregate(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &[
                "aggregate",
                "pipeline",
                "cursor",
                "explain",
                "allowDiskUse",
                "hint",
                "let",
                "collation",
            ],
        )?;
        let database = string(command, "$db")?;
        let collection = match command.get("aggregate") {
            Some(Bson::String(name)) => Some(name.as_str()),
            Some(value) if crate::compare::rank(value) == 10 => {
                if crate::compare::compare(value, &Bson::Int32(1))? != std::cmp::Ordering::Equal {
                    return Err(Error::bad_value(
                        "aggregate requires a collection name or 1",
                    ));
                }
                None
            }
            _ => return Err(type_error("aggregate", "collection name")),
        };
        let empty = Document::new();
        let mut values = None;
        let mut batch_size = None;
        let mut hint = Hint::None;
        let mut variables = &empty;
        let mut collation = None;
        // IDL checks each supplied field before validating the collation
        // contents or parsing pipeline stages. Preserve request field order.
        for (field, value) in command {
            match field.as_str() {
                "pipeline" => {
                    let stages = value.as_array().ok_or_else(|| type_error(field, "array"))?;
                    if stages.iter().any(|value| value.as_document().is_none()) {
                        return Err(type_error("pipeline stage", "object"));
                    }
                    values = Some(stages);
                }
                "explain" | "allowDiskUse" => {
                    if !matches!(value, Bson::Boolean(_)) {
                        return Err(type_error(field, "boolean"));
                    }
                }
                "cursor" => {
                    let options = value
                        .as_document()
                        .ok_or_else(|| type_error(field, "object"))?;
                    batch_size = Some(cursor_batch_size(options, 101)?);
                }
                "hint" => hint = Hint::parse(Some(value))?,
                "let" => {
                    variables = match value {
                        Bson::Document(spec) => spec,
                        Bson::Null | Bson::Undefined => &empty,
                        _ => return Err(type_error(field, "object")),
                    };
                }
                "collation" => collation = crate::collation::read_option(Some(value), false)?,
                _ => (),
            }
        }
        let values =
            values.ok_or_else(|| Error::new(40414, "IDLFailedToParse", "pipeline is required"))?;
        if command.get_bool("explain").unwrap_or(false) {
            return Err(Error::unsupported("aggregation explain is not implemented"));
        }
        let batch_size = match batch_size {
            Some(value) => value,
            None if command.contains_key("explain") => 101,
            None => {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "aggregate requires a cursor option",
                ))
            }
        };
        if let Some(spec) = collation.filter(|spec| !spec.is_empty()) {
            crate::collation::binary(spec)?;
        }
        crate::pipeline_stage::validate_envelope(values)?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .bind_let(variables)?;
        let mut pipeline = crate::aggregate::Pipeline::parse(
            values,
            &context,
            command.get_bool("allowDiskUse").unwrap_or(true),
            &hint,
        )?;
        pipeline.set_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        let collection = collection.ok_or_else(|| {
            Error::new(
                73,
                "InvalidNamespace",
                "collectionless aggregation requires a source stage",
            )
        })?;
        let mut cursor = Cursor {
            database: database.into(),
            collection: collection.into(),
            api: command::ApiParameters::from_validated(command),
            generation: None,
            source: CursorSource::Aggregate(Box::new(pipeline)),
            remaining: None,
            skip: 0,
            touched: Instant::now(),
        };
        let (batch, more) = self
            .engine
            .store
            .transaction(&mut self.worker, |tx| {
                cursor.generation = tx.collection_generation(database, collection)?;
                let CursorSource::Aggregate(pipeline) = &mut cursor.source else {
                    unreachable!()
                };
                pipeline.resolve_hint(
                    tx,
                    database,
                    collection,
                    &hint,
                    cursor.generation.is_some(),
                )?;
                cursor.data_page(tx, batch_size, true)
            })
            .map_err(|error| {
                error.with_plan_context(|| {
                    let CursorSource::Aggregate(pipeline) = &mut cursor.source else {
                        unreachable!()
                    };
                    pipeline.hint_diagnostic(database, collection)
                })
            })?;
        self.first_batch(cursor, batch, more)
    }

    fn find(&mut self, command: &Document) -> Result<Document> {
        validate_fields(
            command,
            &[
                "find",
                "filter",
                "projection",
                "sort",
                "hint",
                "skip",
                "allowDiskUse",
                "limit",
                "batchSize",
                "singleBatch",
                "let",
                "collation",
            ],
        )?;
        let database = string(command, "$db")?;
        let collection = string(command, "find")?;
        let empty = Document::new();
        let mut filter = &empty;
        let mut variables = &empty;
        let mut projection_spec = &empty;
        let mut sort_spec = None;
        let mut collation = None;
        let mut limit = 0;
        let mut skip = 0;
        let mut batch_size = 101;
        let mut allow_disk = true;
        let mut single_batch = false;
        let mut hint = Hint::None;
        for (field, value) in command {
            match field.as_str() {
                "filter" => {
                    filter = value
                        .as_document()
                        .ok_or_else(|| type_error(field, "object"))?
                }
                "projection" => {
                    projection_spec = value
                        .as_document()
                        .ok_or_else(|| type_error(field, "object"))?
                }
                "sort" => {
                    sort_spec = Some(
                        value
                            .as_document()
                            .ok_or_else(|| type_error(field, "object"))?,
                    )
                }
                "let" => {
                    variables = match value {
                        Bson::Document(spec) => spec,
                        Bson::Null | Bson::Undefined => &empty,
                        _ => return Err(type_error(field, "object")),
                    };
                }
                "collation" => collation = crate::collation::read_option(Some(value), true)?,
                "limit" => limit = find_count(command, field, 0)?,
                "skip" => skip = find_count(command, field, 0)?,
                "batchSize" => batch_size = find_count(command, field, 101)?,
                "allowDiskUse" => allow_disk = boolean(command, field, true)?,
                "singleBatch" => single_batch = boolean(command, field, false)?,
                "hint" => hint = Hint::parse(Some(value))?,
                _ => (),
            }
        }
        if let Some(spec) = collation.filter(|spec| !spec.is_empty()) {
            crate::collation::binary(spec)?;
        }
        // Envelope validation precedes binding; binding precedes parsing the
        // sort, filter and projection expressions, even for an empty source.
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .for_query()
            .bind_let(variables)?;
        let sort = sort_spec.map(Sort::parse).transpose()?.flatten();
        let natural_sort = sort.as_ref().and_then(|sort| sort.natural_reverse);
        let natural_hint = hint.natural_direction()?;
        if natural_sort.is_some() && hint.index() {
            return Err(Error::bad_value(
                "index hint not allowed with $natural sort",
            ));
        }
        if natural_sort
            .zip(natural_hint)
            .is_some_and(|(sort, hint)| sort != hint)
        {
            return Err(Error::bad_value(
                "$natural hint and sort must use the same direction",
            ));
        }
        let direction = natural_sort.or(natural_hint);
        let reverse = direction.unwrap_or(false);
        let disable_point = direction.is_some() || hint.explicit();
        let sort = sort.filter(|sort| sort.natural_reverse.is_none());
        let mut query = Query::parse_unoptimized(filter, &context)?;
        // Empty membership selects EOF before sort validation. Folding a
        // constant $expr has different plan behavior, so inspect the original
        // predicate tree before optimization removes or creates this shape.
        let plan_eof = query.trivially_false();
        let mut projection = Projection::parse_unoptimized(projection_spec, &context)?;
        if projection.needs_position() && query.uses_expression() {
            return Err(Error::new(
                224,
                "QueryFeatureNotAllowed",
                "$expr is not allowed with positional projection",
            ));
        }
        query.optimize()?;
        query.clear_expression_caches();
        projection.optimize()?;
        if projection.needs_position() {
            query.normalize();
        }
        // The reference's literal _id fast path does not evaluate a sort.
        // Explicit $eq and a nonzero skip still use the ordinary sort plan.
        let literal_id = filter.get("_id").is_some_and(
            |value| !matches!(value, Bson::Document(document) if document.contains_key("$eq")),
        );
        let sort = if !disable_point
            && skip == 0
            && filter.len() == 1
            && literal_id
            && query.fast_point_id().is_some()
        {
            None
        } else {
            sort
        };
        let secondary = hint.secondary();
        let index_sort =
            !secondary && direction.is_none() && sort.as_ref().is_some_and(Sort::sorts_identifier);
        let trial =
            if !secondary && !plan_eof && direction.is_none() && (sort.is_none() || index_sort) {
                query.identifier_trials()?
            } else {
                None
            };
        let trial_reverse = index_sort.then(|| !sort.as_ref().unwrap().fields[0].1);
        let branches = if !secondary && direction.is_none() {
            query.identifier_branches()?.map(|branches| {
                let order = if index_sort {
                    crate::index_branches::Order::Sorted(!sort.as_ref().unwrap().fields[0].1)
                } else {
                    crate::index_branches::Order::Sequential
                };
                crate::index_branches::Cursor::new(branches, order)
            })
        } else {
            None
        };
        let bounds = if !secondary && direction.is_none() {
            query.identifier_bounds()?.map(Arc::new)
        } else {
            None
        };
        let order = if index_sort {
            ScanOrder::Identifier(!sort.as_ref().unwrap().fields[0].1)
        } else if hint.index() || bounds.is_some() {
            ScanOrder::Identifier(false)
        } else {
            ScanOrder::Natural(reverse)
        };
        // EOF and literal identifier plans do not clone expression trees.
        // Other plans serialize them only after resolving an existing source.
        let literal_point = !disable_point
            && skip == 0
            && filter.len() == 1
            && literal_id
            && query.fast_point_id().is_some();
        let serialization_error = if plan_eof || literal_point {
            None
        } else {
            query
                .validate_expression_serialization()
                .and_then(|_| projection.validate_serialization(false))
                .err()
        };
        if !secondary {
            query.prepare_expression_constants(bounds.is_some());
        }
        let sort = sort.filter(|_| !index_sort);
        let cache_key = if trial.is_some() && !hint.explicit() {
            Some(crate::plan_cache::Key::new(
                &query,
                projection.cache_fields(),
                trial_reverse,
                command.get_bool("apiStrict").unwrap_or(false),
            )?)
        } else {
            None
        };
        let mut cursor = Cursor {
            database: database.into(),
            collection: collection.into(),
            api: command::ApiParameters::from_validated(command),
            generation: None,
            source: if secondary {
                CursorSource::Secondary(Box::new(crate::secondary_scan::Cursor::new(
                    query, projection, sort, allow_disk, plan_eof,
                )))
            } else if let Some(plans) = trial {
                CursorSource::Trial(Box::new(
                    crate::plan_trial::Executor::new(
                        plans,
                        trial_reverse,
                        query,
                        projection,
                        skip,
                        limit,
                    )
                    .with_cache(cache_key),
                ))
            } else {
                CursorSource::Data {
                    query,
                    projection: Box::new(projection),
                    after: None,
                    pending: None,
                    sort: sort.map(Box::new),
                    allow_disk,
                    order,
                    bounds,
                    branches,
                    plan_eof,
                    disable_point,
                }
            },
            remaining: (limit > 0).then_some(limit),
            skip,
            touched: Instant::now(),
        };
        let (batch, more) = self
            .engine
            .store
            .transaction(&mut self.worker, |tx| {
                cursor.generation = tx.collection_generation(database, collection)?;
                if !hint.explicit() && direction.is_none() && !plan_eof {
                    if let CursorSource::Data {
                        query,
                        projection,
                        sort: Some(sort),
                        allow_disk,
                        bounds: None,
                        ..
                    } = &cursor.source
                    {
                        if let Some(index) = tx.automatic_sort_index(
                            database,
                            collection,
                            query,
                            sort,
                            command.get_bool("apiStrict").unwrap_or(false),
                        )? {
                            let mut source = crate::secondary_scan::Cursor::new(
                                query.clone(),
                                (**projection).clone(),
                                Some((**sort).clone()),
                                *allow_disk,
                                false,
                            );
                            source.resolve_index(index)?;
                            cursor.source = CursorSource::Secondary(Box::new(source));
                        }
                    }
                }
                if let CursorSource::Secondary(source) = &mut cursor.source {
                    if secondary {
                        source.resolve(
                            tx,
                            database,
                            collection,
                            &hint,
                            command.get_bool("apiStrict").unwrap_or(false),
                        )?;
                    }
                } else {
                    hint.validate_collection(cursor.generation.is_some())?;
                }
                if cursor.generation.is_some() {
                    if let Some(error) = &serialization_error {
                        return Err(error.clone());
                    }
                }
                cursor.data_page(tx, batch_size, true)
            })
            .map_err(|error| {
                error.with_plan_context(|| {
                    crate::query::PlanContext {
                        batch_size: command
                            .get("batchSize")
                            .filter(|value| !matches!(value, Bson::Null | Bson::Undefined))
                            .map(|_| batch_size),
                        limit: (limit != 0).then_some(limit as u64),
                        skip: skip as u64,
                        sort: sort_spec,
                        projection: Some(crate::query::ProjectionSpec::Bson(projection_spec)),
                        collation: collation.filter(|spec| !spec.is_empty()),
                        ..crate::query::PlanContext::new(
                            database,
                            collection,
                            cursor.diagnostic_query(),
                        )
                    }
                    .format()
                })
            })?;
        self.first_batch(cursor, batch, more && !single_batch)
    }

    fn first_batch(
        &mut self,
        cursor: Cursor,
        batch: Vec<Document>,
        more: bool,
    ) -> Result<Document> {
        let database = cursor.database.clone();
        let collection = cursor.collection.clone();
        let id = if more {
            let mut cursors = self
                .engine
                .cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
            cursors
                .active
                .retain(|_, cursor| cursor.touched.elapsed() < CURSOR_TTL);
            // Sort executors enforce their own memory budgets. An aggregate
            // registry cap would reject valid cursors based on unrelated work.
            let id = loop {
                let bytes = bson::Uuid::new().bytes();
                let candidate = i64::from_le_bytes(bytes[..8].try_into().unwrap()) & i64::MAX;
                if candidate != 0 && !cursors.active.contains_key(&candidate) {
                    break candidate;
                }
            };
            cursors.active.insert(id, cursor);
            id
        } else {
            0
        };
        Ok(cursor_response(
            &database,
            &collection,
            id,
            "firstBatch",
            batch,
        ))
    }

    fn page(&mut self, cursor: &mut Cursor, batch_size: usize) -> Result<(Vec<Document>, bool)> {
        cursor.touched = Instant::now();
        if let CursorSource::Catalog { snapshot } = &mut cursor.source {
            return snapshot.page(batch_size);
        }
        self.engine.store.transaction(&mut self.worker, |tx| {
            cursor.data_page(tx, batch_size, false)
        })
    }

    fn get_more(&mut self, command: &Document) -> Result<Document> {
        validate_fields(command, &["getMore", "collection", "batchSize"])?;
        let database = string(command, "$db")?;
        let collection = string(command, "collection")?;
        let batch_size = match find_count(command, "batchSize", 0)? {
            0 => usize::MAX,
            count => count,
        };
        let id = match command.get("getMore") {
            Some(Bson::Int64(id)) => *id,
            None | Some(Bson::Null | Bson::Undefined) => {
                return Err(Error::new(40414, "IDLFailedToParse", "getMore is required"));
            }
            _ => return Err(type_error("getMore", "long")),
        };
        if collection.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid namespace for getMore: {database}"),
            ));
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
            .ok_or_else(|| Error::new(43, "CursorNotFound", format!("cursor id {id} not found")))?;
        if cursor.database != database || cursor.collection != collection {
            return Err(Error::new(
                13,
                "Unauthorized",
                "getMore namespace does not match the cursor namespace",
            ));
        }
        // A rejected continuation must neither advance nor destroy the cursor.
        cursor.api.validate_continuation(command)?;
        let (batch, more) = match self.page(cursor, batch_size) {
            Ok(result) => result,
            Err(error) => {
                cursors.active.remove(&id);
                return Err(error);
            }
        };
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

fn drop_database_parameter(value: Option<&Bson>) -> Result<()> {
    let one = match value {
        Some(Bson::Int32(value)) => *value == 1,
        Some(Bson::Int64(value)) => *value == 1,
        Some(Bson::Double(value)) => (1.0..2.0).contains(value),
        Some(Bson::Decimal128(value)) => decimal_rounds_to_one(value),
        None | Some(Bson::Null) => {
            return Err(Error::new(
                40414,
                "IDLFailedToParse",
                "dropDatabase is required",
            ))
        }
        _ => return Err(type_error("dropDatabase", "number")),
    };
    if !one {
        return Err(Error::new(
            5255100,
            "Location5255100",
            "have to pass 1 as dropDatabase parameter",
        ));
    }
    Ok(())
}

fn decimal_rounds_to_one(value: &bson::Decimal128) -> bool {
    // The reference coerces this command's Decimal128 argument with ties-to-even
    // rounding, while doubles truncate. Compare the exact interval (0.5, 1.5)
    // without rounding a 34-digit coefficient through binary floating point.
    let text = value.to_string();
    let (mantissa, power) = text.split_once('E').unwrap_or((&text, "0"));
    let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let (Ok(coefficient), Ok(power)) = (
        format!("{whole}{fractional}").parse::<u128>(),
        power.parse::<i32>(),
    ) else {
        return false;
    };
    let exponent = power - fractional.len() as i32;
    if exponent >= 0 {
        return coefficient == 1 && exponent == 0;
    }
    let Some(scale) = 10u128.checked_pow((-exponent) as u32) else {
        return false;
    };
    coefficient * 2 > scale && coefficient * 2 < scale * 3
}

fn split_namespace(namespace: &str) -> Result<(&str, &str)> {
    namespace.split_once('.').ok_or_else(|| {
        Error::new(
            73,
            "InvalidNamespace",
            "expected a database.collection namespace",
        )
    })
}

fn string<'a>(document: &'a Document, field: &str) -> Result<&'a str> {
    document
        .get_str(field)
        .map_err(|_| type_error(field, "string"))
}

fn empty_timestamp_bypass(command: &Document) -> Result<bool> {
    if command.contains_key("bypassEmptyTsReplacement") && command.get_bool("apiStrict") == Ok(true)
    {
        return Err(Error::new(
            323,
            "APIStrictError",
            "bypassEmptyTsReplacement is not in API Version 1",
        ));
    }
    boolean(command, "bypassEmptyTsReplacement", false)
}

fn boolean(document: &Document, field: &str, default: bool) -> Result<bool> {
    match document.get(field) {
        None => Ok(default),
        Some(Bson::Boolean(value)) => Ok(*value),
        _ => Err(type_error(field, "boolean")),
    }
}

fn update_flag(document: &Document, field: &str) -> Result<bool> {
    if matches!(document.get(field), Some(Bson::Null | Bson::Undefined)) {
        return Ok(false);
    }
    boolean(document, field, false)
}

fn integer(document: &Document, field: &str, default: Option<i64>) -> Result<i64> {
    match document.get(field) {
        Some(Bson::Int32(value)) => Ok(i64::from(*value)),
        Some(Bson::Int64(value)) => Ok(*value),
        None if default.is_some() => Ok(default.unwrap()),
        _ => Err(type_error(field, "integer")),
    }
}

pub(crate) fn cursor_batch_size(options: &Document, default: usize) -> Result<usize> {
    let mut batch_size = default;
    for field in options.keys() {
        if field != "batchSize" {
            return Err(Error::new(
                40415,
                "IDLUnknownField",
                "unknown cursor option",
            ));
        }
        batch_size = find_count(options, field, default)?;
    }
    Ok(batch_size)
}

fn find_count(document: &Document, field: &str, default: usize) -> Result<usize> {
    let value = match document.get(field) {
        None | Some(Bson::Null | Bson::Undefined) => return Ok(default),
        Some(value) => {
            crate::key::numeric_i64(value)?.ok_or_else(|| type_error(field, "number"))?
        }
    };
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

pub(crate) fn write_concern(command: &Document) -> Result<()> {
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

fn write_error(index: usize, mut error: Error, preceding_errors: usize) -> Document {
    // Only the first two errors retain arbitrarily large reasons. Later small
    // messages still survive, independently of the earlier messages' sizes.
    if preceding_errors >= 2 && error.message.len() > 1024 * 1024 {
        error.message.clear();
    }
    doc! { "index": index as i32, "code": error.code, "errmsg": Bson::from_string_bytes(error.message) }
}

fn write_response(count: i64, errors: Vec<Document>) -> Result<Document> {
    // Serialization follows batch execution. A large diagnostic must not
    // prevent later unordered statements from performing their writes.
    for error in &errors {
        // BSON framing and the fixed index/code/errmsg fields occupy 39 bytes.
        let size = 39 + error.get_str("errmsg").unwrap().len();
        let limit = crate::MAX_BSON_BYTES + 16 * 1024;
        if size > limit {
            let index = error.get_i32("index").unwrap();
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                format!(
                    "BSONObj size: {size} (0x{size:X}) is invalid. Size must be between 0 and {limit}(16MB) First element: index: {index}"
                ),
            ));
        }
    }
    let count = i32::try_from(count)
        .map(Bson::Int32)
        .unwrap_or(Bson::Int64(count));
    let mut response = doc! { "ok": 1.0, "n": count };
    if !errors.is_empty() {
        response.insert("writeErrors", errors);
    }
    Ok(response)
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
