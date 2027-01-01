//! Document commands. Every accepted option has an explicit implementation;
//! unsupported query shapes fail before any document mutation.
use crate::catalog::Snapshot;
use crate::command::{self, validate_api, validate_fields};
use crate::deployment_command::test_commands;
use crate::error::{Error, Result};
use crate::hint::{Hint, ScanOrder};
use crate::projection::Projection;
use crate::query::Query;
use crate::sort::{Sort, Sorted, Sorter};
use crate::storage::Worker;
use crate::storage::{DocumentTransaction, Store};
use crate::MAX_WRITE_BATCH_SIZE;
use bson::{doc, Bson, Document};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "apply_ops.rs"]
pub(crate) mod apply_ops;
#[path = "document_explain.rs"]
mod explain;
#[path = "document_input.rs"]
mod input;
#[path = "document_local.rs"]
mod local;
#[path = "map_reduce.rs"]
pub(crate) mod map_reduce;
#[path = "document_merge.rs"]
mod merge;
#[path = "document_out.rs"]
mod out;
#[cfg(target_os = "linux")]
#[path = "document_relay.rs"]
pub(crate) mod relay;
#[path = "document_replica.rs"]
mod replica;
#[path = "document_retry.rs"]
mod retry;
#[path = "document_tailable.rs"]
mod tailable;
#[path = "document_transaction.rs"]
mod transaction;
#[path = "document_views.rs"]
mod views;

const CURSOR_TTL: Duration = Duration::from_secs(600);

#[path = "document_batches.rs"]
mod batches;
#[path = "bulk_write.rs"]
mod bulk_write;
#[path = "write_request.rs"]
mod write_request;
#[path = "write_statement.rs"]
mod write_statement;

pub struct Engine {
    store: Arc<Store>,
    profiler: Arc<crate::profiler::Profiler>,
    cursors: Arc<Mutex<Cursors>>,
    sessions: Arc<crate::session_cache::Cache>,
    parameters: Arc<crate::parameters::Parameters>,
    test_commands: Option<Arc<test_commands::Endpoints>>,
}

#[derive(Default)]
struct Cursors {
    active: HashMap<i64, Cursor>,
    pinned: HashMap<i64, Pinned>,
    opened: i64,
    continued: i64,
    timed_out: i64,
}

struct Pinned {
    routed: bool,
    metadata_check: bool,
    no_timeout: bool,
    owner: Option<crate::authorization::access::Owner>,
    database: String,
    collection: String,
    session: Option<crate::session::Id>,
    interrupted: Arc<AtomicI32>,
}

impl Cursors {
    fn expire(&mut self) {
        let before = self.active.len();
        self.active.retain(|_, cursor| cursor.retained());
        self.timed_out += (before - self.active.len()) as i64;
    }

    fn kill_sessions(&mut self, selected: impl Fn(&crate::session::Id) -> bool) {
        let matches = |session: &Option<crate::session::Id>| {
            session.as_ref().is_some_and(|id| selected(&id.parent()))
        };
        self.active.retain(|_, cursor| !matches(&cursor.session));
        for cursor in self.pinned.values() {
            if matches(&cursor.session) {
                crate::session_cache::mark_interrupted(&cursor.interrupted, 237);
            }
        }
    }
}

/// An executing getMore owns its cursor without holding the registry mutex.
/// Drop clears the pin on errors or unwinding and releases its retained data.
struct CursorPin {
    engine: Arc<Engine>,
    id: i64,
    cursor: Option<Cursor>,
}

impl CursorPin {
    fn finish(mut self, more: bool) -> Result<()> {
        let mut cursors = self
            .engine
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        cursors.pinned.remove(&self.id);
        crate::session_cache::check_interrupt()?;
        if self
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.diagnostic.returned_second_batch())
        {
            cursors.continued += 1;
        }
        if more {
            cursors
                .active
                .insert(self.id, self.cursor.take().expect("pinned cursor"));
        }
        Ok(())
    }
}

impl Drop for CursorPin {
    fn drop(&mut self) {
        if let Ok(mut cursors) = self.engine.cursors.lock() {
            cursors.pinned.remove(&self.id);
        }
    }
}

struct Cursor {
    diagnostic: crate::cursor_diagnostic::Diagnostic,
    collation: crate::collation::Collation,
    database: String,
    collection: String,
    api: command::ApiParameters,
    session: Option<crate::session::Id>,
    generation: Option<[u8; 12]>,
    identifier: Option<[u8; 12]>,
    source: CursorSource,
    remaining: Option<usize>,
    skip: usize,
    remaining_time: Option<Duration>,
    touched: Instant,
}

enum DocumentInput {
    ListCatalog(Option<crate::storage::list_catalog::Source>),
    ClusterCatalog(crate::storage::catalog_stage::Request),
    ShardedDistribution,
    CollectionStats(crate::collection_source::Kind, String),
    Snapshot(Box<Snapshot>),
    Single(Option<crate::expression_value::Value>),
    Statistics(crate::collection_stats::Stage),
    Sessions(crate::session_listing::Local),
    QuerySettings(crate::query_settings::Listing),
    SampledQueries(Option<String>),
}

enum CursorSource {
    Changes(Box<crate::change_stream::Stream>),
    Aggregate {
        pipeline: Box<crate::aggregate::Pipeline>,
        collection: String,
        output: Option<Box<out::Target>>,
    },
    Documents {
        pipeline: Box<crate::aggregate::Pipeline>,
        output: Option<Box<out::Target>>,
        input: DocumentInput,
    },
    Operations {
        pipeline: Box<crate::aggregate::Pipeline>,
        source: crate::operation_source::Source,
    },
    Secondary(Box<crate::secondary_scan::Cursor>),
    Trial(Box<crate::plan_trial::Executor>),
    Data {
        tail: Option<Box<tailable::State>>,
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
        // A router materializes the merge before returning any batch.
        // If a shard was unavailable, every page uses that incomplete set.
        partial: bool,
    },
    Catalog {
        snapshot: Snapshot,
    },
}

impl Cursor {
    fn partial_results(&self) -> bool {
        matches!(self.source, CursorSource::Sorted { partial: true, .. })
    }

    fn retained(&self) -> bool {
        self.session.is_some()
            || self.diagnostic.no_timeout()
            || self.touched.elapsed() < CURSOR_TTL
    }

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
        if let CursorSource::Documents {
            pipeline, input, ..
        } = &mut self.source
        {
            let context = if self.diagnostic.is_new() {
                "PlanExecutor error during aggregation"
            } else {
                "Executor error during getMore"
            };
            // A zero-sized first batch defers the catalog read until getMore.
            if batch_size != 0 && pipeline.needs_input() {
                input
                    .open_catalog(tx, &self.database)
                    .map_err(|error| error.with_executor_context(context))?;
            }
            return pipeline
                .page_document_source(tx, &self.database, batch_size, || input.next())
                .map_err(|error| error.with_executor_context(context));
        }
        if let CursorSource::Aggregate {
            pipeline,
            collection,
            ..
        } = &mut self.source
        {
            return pipeline
                .page(tx, &self.database, collection, self.generation, batch_size)
                .map_err(|error| {
                    if collection != &self.collection
                        && pipeline.source_is_query_plan()
                        && error.code == 175
                    {
                        return error.before_execution();
                    }
                    error.with_executor_context(if first {
                        "PlanExecutor error during aggregation"
                    } else {
                        "Executor error during getMore"
                    })
                });
        }
        let identity = tx.collection_scan_identity(&self.database, &self.collection)?;
        if identity.map(|(id, _)| id) != self.generation {
            if let Some(tail) = self.tail() {
                return Err(tail.dropped(tx, &self.database, &self.collection)?);
            }
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        if self.generation.is_none() {
            return Ok((Vec::new(), false));
        }
        if self.identifier.is_some() && self.identifier != identity.map(|(_, id)| id) {
            return Err(Error::index_dropped("_id_"));
        }
        self.find_page(tx, batch_size, first)
            .map(|(rows, more)| (rows, more || self.keep_at_eof()))
            .map_err(|error| {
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
        if self.tail().is_some() {
            return self.tail_page(tx, batch_size, first);
        }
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
                let project_before =
                    top.is_none() && !filter && projection.can_project_before_sort(&sort.fields);
                let mut sorter = Sorter::new(*sort, *allow_disk, top);
                sorter.projection_before_sort = project_before;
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
                let projection = if project_before {
                    Box::new(Projection::parse(&Document::new())?)
                } else {
                    std::mem::replace(projection, Box::new(Projection::parse(&Document::new())?))
                };
                let query = std::mem::replace(query, Query::parse(&Document::new())?);
                self.source = CursorSource::Sorted {
                    rows,
                    projection,
                    query,
                    filter,
                    defer_limit_eof,
                    partial: false,
                };
            }
        }
        if let CursorSource::Sorted {
            rows,
            projection,
            query,
            filter,
            defer_limit_eof,
            ..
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
                .get_with_record(&self.database, &self.collection, id)?
                .into_iter()
                .map(|(document, record_id)| {
                    crate::explain::advanced(crate::explain::Advanced::Match);
                    crate::explain::advanced(crate::explain::Advanced::Select);
                    let result = projection.apply_record(document, query, record_id)?;
                    crate::explain::advanced(crate::explain::Advanced::Project);
                    Ok(result)
                })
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
        // An exact identifier predicate can discard keys before reading BSON.
        // Residual filters must still fetch each candidate before skipping.
        let index_skip =
            if order.identifier() && !matched_in_branches && query.count_identifier_exact() {
                std::mem::take(&mut self.skip)
            } else {
                0
            };
        let (scanned, next) = tx.scan_batch_with(
            &self.database,
            &self.collection,
            after.as_deref(),
            crate::storage::CursorScan {
                index_skip,
                limit: size,
                budget: crate::cursor_batch::Budget::find(first),
                pending: pending.take(),
                identifier: order.identifier(),
                bounds: bounds.clone(),
                branches: branches.as_mut(),
            },
            order.reverse(),
            |document, id| {
                if !matched_in_branches && !query.matches(&document)? {
                    return Ok(None);
                }
                crate::explain::advanced(crate::explain::Advanced::Match);
                if self.skip != 0 {
                    self.skip -= 1;
                    return Ok(None);
                }
                crate::explain::advanced(crate::explain::Advanced::Select);
                let result = projection.apply_record(document, query, id)?;
                crate::explain::advanced(crate::explain::Advanced::Project);
                Ok(Some(result))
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
    pub(crate) fn sampling_operations(&self) -> Vec<Document> {
        self.store.replica.get().map_or_else(Vec::new, |node| {
            node.sampler.operations(crate::router::active())
        })
    }

    pub(crate) fn resharding_operations(&self) -> Result<Vec<Document>> {
        match self.store.replica.get() {
            Some(node) if node.writable_primary() => node.replacements.current_operations(),
            _ => Ok(Vec::new()),
        }
    }

    pub(crate) fn idle_cursors(&self, host: &str, all_users: bool) -> Result<Vec<Document>> {
        let snapshots: Vec<_> = self
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
            .active
            .iter()
            .filter(|(_, cursor)| cursor.retained())
            .filter(|(_, cursor)| {
                crate::authorization::access::may_observe(
                    cursor.diagnostic.owner.as_ref(),
                    all_users,
                )
            })
            .map(|(id, cursor)| {
                let plan = match &cursor.source {
                    CursorSource::Aggregate { .. } | CursorSource::Documents { .. } => {
                        "MAKO AGGREGATE"
                    }
                    CursorSource::Operations { .. } => "MAKO CURRENT_OP",
                    CursorSource::Changes(_) => "MAKO CHANGE STREAM",
                    CursorSource::Secondary(_) => "MAKO SECONDARY_SCAN",
                    CursorSource::Trial(_) => "MAKO MULTI_PLAN",
                    CursorSource::Data { .. } => "MAKO DOCUMENT_SCAN",
                    CursorSource::Sorted { .. } => "MAKO SORT",
                    CursorSource::Catalog { .. } => "MAKO CATALOG",
                };
                (
                    *id,
                    cursor.database.clone(),
                    cursor.collection.clone(),
                    cursor.session.clone(),
                    cursor.diagnostic.clone(),
                    plan,
                )
            })
            .collect();
        snapshots
            .into_iter()
            .map(|(id, database, collection, session, diagnostic, plan)| {
                let mut row =
                    doc! {"type":"idleCursor","host":host,"ns":format!("{database}.{collection}")};
                if let Some(session) = session {
                    row.insert("lsid", session.to_document());
                }
                row.insert("planSummary", plan);
                row.insert("cursor", diagnostic.document(id));
                Ok(row)
            })
            .collect()
    }

    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Self::with_session_options(store, crate::session_options::Options::default())
    }

    pub fn with_session_options(
        store: Arc<Store>,
        options: crate::session_options::Options,
    ) -> Arc<Self> {
        Self::configured(
            store,
            crate::parameters::Parameters::new(options, None, true),
        )
    }

    pub(crate) fn config_server(&self) -> bool {
        self.store.config_server() && self.store.replica.get().is_some()
    }

    pub fn for_listener(
        store: Arc<Store>,
        mut startup: crate::startup::Startup,
        address: std::net::SocketAddr,
    ) -> Result<Arc<Self>> {
        if let Some(name) = startup.replica_set.take() {
            if store.replica.get().is_some() {
                return Err(Error::new(
                    23,
                    "AlreadyInitialized",
                    "replica set already running",
                ));
            }
            if let Some(peer) = &startup.shard_peer {
                peer.check_listener(address, store.config_server())?;
            }
            let mut node = crate::replica::Node::open(
                &store,
                name,
                address,
                Arc::clone(&startup.limits),
                startup.oplog,
                startup.peers.take(),
            )?;
            node.shard_peer = startup.shard_peer.take();
            store
                .replica
                .set(node)
                .map_err(|_| Error::new(23, "AlreadyInitialized", "replica set already running"))?;
        }
        Ok(Self::with_startup(store, startup))
    }

    pub fn with_startup(store: Arc<Store>, startup: crate::startup::Startup) -> Arc<Self> {
        assert!(
            startup.replica_set.is_none(),
            "replica set startup needs the bound listener address"
        );
        let mut parameters = crate::parameters::Parameters::new(
            startup.sessions,
            Some(startup.response),
            startup.allow_disk,
        );
        parameters.tls = startup.tls;
        parameters.log = startup.log;
        parameters.limits = startup.limits;
        parameters.authentication = Arc::new(startup.authentication);
        parameters.scripting = startup.scripting;
        if startup.router.is_some() {
            parameters.enable_router();
        }
        Self::configured(store, parameters)
    }

    pub(crate) fn authentication(&self) -> &Arc<crate::authorization::Settings> {
        self.parameters.endpoint_auth()
    }

    pub(crate) fn log_options(&self) -> Option<&crate::server_admin::LogOptions> {
        self.parameters.log.as_ref()
    }

    pub(crate) fn tls(&self) -> &crate::tls::Listener {
        self.parameters.endpoint_tls()
    }

    fn configured(store: Arc<Store>, mut parameters: crate::parameters::Parameters) -> Arc<Self> {
        parameters.store = Arc::downgrade(&store);
        Arc::new(Self {
            store,
            profiler: Arc::default(),
            sessions: crate::session_cache::Cache::new(parameters.sessions.maximum),
            test_commands: parameters.sessions.enable_test_commands.then(Arc::default),
            parameters: Arc::new(parameters),
            cursors: Arc::default(),
        })
    }

    pub(crate) fn profiling(&self) -> (&crate::profiler::Profiler, &Store) {
        (&self.profiler, &self.store)
    }

    pub(crate) fn ttl_metrics(&self) -> Document {
        self.parameters.ttl.snapshot()
    }

    pub(crate) fn image_stats(&self, worker: &mut Worker) -> Result<Option<Document>> {
        let Some(node) = self.store.replica.get().filter(|n| n.initialized()) else {
            return Ok(None);
        };
        let seconds = self
            .store
            .read_transaction(worker, |tx| tx.image_lifetime())?;
        Ok(Some(node.image_metrics.snapshot(seconds)))
    }

    pub(crate) fn cursor_metrics(&self) -> Result<Document> {
        let cursors = self
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        let pinned = cursors.pinned.len() as i64;
        let total = cursors.active.len() as i64 + pinned;
        let no_timeout = cursors
            .active
            .values()
            .filter(|c| c.diagnostic.no_timeout())
            .count() as i64
            + cursors.pinned.values().filter(|c| c.no_timeout).count() as i64;
        Ok(
            doc! {"moreThanOneBatch":cursors.continued,"timedOut":cursors.timed_out,"totalOpened":cursors.opened,
            "open":{"multiTarget":0_i64,"noTimeout":no_timeout,"pinned":pinned,"queuedData":0_i64,"singleTarget":0_i64,"total":total}},
        )
    }

    pub(crate) fn catalog_counts(&self, worker: &mut Worker) -> Result<Document> {
        self.store.catalog_counts(worker)
    }

    pub(crate) fn persistent(&self) -> bool {
        self.store.persistent()
    }

    pub(crate) fn session_count(&self) -> Result<i64> {
        self.sessions.active_count()
    }

    pub(crate) fn transaction_stats(&self) -> Option<Document> {
        self.store.replica.get().map(|node| node.metrics.snapshot())
    }

    pub(crate) fn replica_status(&self) -> Result<Option<Document>> {
        let Some(node) = self
            .store
            .replica
            .get()
            .filter(|_| !crate::router::active())
        else {
            return Ok(None);
        };
        // Read membership and the current role under the same discovery
        // lock. Exclude handshake metadata and never wait for a new term.
        let mut discovery = Document::new();
        node.hello(&Document::new(), "hello", &mut discovery, false)?;
        if !discovery.contains_key("setName") {
            return Ok(None);
        }
        let mut repl = Document::new();
        for key in [
            "hosts",
            "setName",
            "setVersion",
            "isWritablePrimary",
            "secondary",
            "primary",
            "me",
            "electionId",
        ] {
            if let Some(value) = discovery.remove(key) {
                repl.insert(key, value);
            }
        }
        Ok(Some(repl))
    }

    pub(crate) fn oplog_stats(
        &self,
        worker: &mut Worker,
        status: &mut Document,
        bounds: bool,
        truncation: bool,
    ) -> Result<()> {
        let Some(node) = self.store.replica.get() else {
            return Ok(());
        };
        if node.initialized() {
            if bounds {
                status.insert(
                    "oplog",
                    self.store
                        .read_transaction(worker, |tx| tx.oplog_bounds())?,
                );
            }
            if truncation {
                status.insert("oplogTruncation", node.oplog.statistics());
            }
        } else if bounds {
            let zero = bson::Timestamp {
                time: 0,
                increment: 0,
            };
            status.insert("oplog", doc! {"latestOptime":zero,"earliestOptime":zero});
        }
        Ok(())
    }

    pub(crate) fn stop_backups(&self) {
        self.store.stop_backups()
    }

    pub(crate) fn reset_backups(&self) {
        self.store.reset_backups()
    }

    pub(crate) fn maintain_compaction(&self, shutdown: &AtomicBool) -> Result<()> {
        self.store.maintain_compaction(shutdown)
    }

    pub(crate) fn maintain_checks(&self, shutdown: &AtomicBool) -> Result<()> {
        self.store
            .maintain_checks(&self.parameters.limits, shutdown)
    }

    pub(crate) fn maintain(&self, shutdown: &AtomicBool) -> Result<()> {
        let mut worker = self.store.attach_worker()?;
        let mut local = self
            .store
            .member_local()
            .map(|s| s.attach_worker())
            .transpose()?;
        let mut expiration = crate::storage::ttl::Monitor::new();
        let mut periodic = crate::replica::Periodic::default();
        let mut next_round = Instant::now();
        let mut next_history = next_round + Duration::from_secs(1);
        let mut last_flush = next_round;
        let mut bootstrap = self
            .store
            .replica
            .get()
            .and_then(|node| node.bootstrap_listener());
        while !shutdown.load(Ordering::Acquire) {
            self.cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
                .expire();
            let writable = if let Some(node) = self.store.replica.get() {
                node.elect_if_due(&self.store, &mut worker)?;
                // A launcher may need the underlying Raft leader in order to
                // send replSetInitiate once. This is not yet a MongoDB primary.
                if let Some(address) = bootstrap {
                    if node.initialized() {
                        bootstrap = None;
                    } else if self.store.group().is_some_and(|group| group.term() != 0) {
                        println!("MAKO_MONGODB_RAFT_LEADER={address}");
                        bootstrap = None;
                    }
                }
                if (node.single_voter() || self.store.config_server()) && node.writable_primary() {
                    if let Err(err) = node.sampler.tick(&self.store, &mut worker, &node.limits) {
                        eprintln!("MongoDB query sampling worker failed: {err}");
                    }
                }
                if self.store.config_server() && node.writable_primary() {
                    if let Err(err) = node.replacements.tick(&self.store, &mut worker) {
                        eprintln!("MongoDB placement worker failed: {err}");
                    }
                }
                if self.store.config_server()
                    && node.writable_primary()
                    && Instant::now() >= next_round
                {
                    if let Err(err) = node.balancer.round(&self.store, &mut worker, node) {
                        eprintln!("MongoDB balancer round failed: {err}");
                    }
                    next_round = Instant::now() + std::time::Duration::from_secs(10);
                }
                if let Err(error) = periodic.tick(node, &self.store, &mut worker, Instant::now()) {
                    eprintln!("MongoDB periodic no-op failed: {error}");
                }
                node.writable_primary()
            } else {
                true
            };
            if Instant::now() >= next_history {
                let window = self.parameters.limits.window();
                let flush = last_flush.elapsed() >= Duration::from_secs(60);
                if let Err(error) = self.store.maintain_history(window, writable, flush) {
                    eprintln!("MongoDB history maintenance failed: {error}");
                } else if flush {
                    last_flush = Instant::now();
                }
                next_history = Instant::now() + Duration::from_secs(1);
            }
            let mut reclaimed = (writable || self.store.group().is_none())
                && self.store.reclaim_batch(&mut worker)?;
            if let (Some(private), Some(worker)) = (self.store.member_local(), &mut local) {
                reclaimed |= private.reclaim_batch(worker)?;
            }
            if let Err(error) = self.store.flush_check_overflow(&mut worker, local.as_mut()) {
                eprintln!("MongoDB dbCheck queue report failed: {error}");
            }
            let expiring = expiration.tick(
                &self.parameters,
                &self.store,
                &mut worker,
                local.as_mut(),
                writable,
            );
            std::thread::sleep(Duration::from_millis(if reclaimed || expiring {
                1
            } else {
                50
            }));
        }
        Ok(())
    }

    pub(crate) fn maintain_sessions(&self, shutdown: &AtomicBool) -> Result<()> {
        let disabled = self.parameters.sessions.disable_refresh;
        if disabled && self.store.replica.get().is_none() {
            return Ok(());
        }
        let mut worker = self.store.attach_worker()?;
        let mut next = Instant::now();
        let mut reap = next;
        let mut secondary = next;
        while !shutdown.load(Ordering::Acquire) {
            let started = Instant::now();
            if started >= reap {
                if let Some(node) = self.store.replica.get() {
                    node.participants.reap()?;
                    #[cfg(any(test, feature = "test-memory"))]
                    node.history.expire(node.limits.window());
                }
                reap = started + Duration::from_secs(1);
            }
            if disabled
                || self
                    .store
                    .replica
                    .get()
                    .is_some_and(|node| !node.writable_primary())
            {
                if !disabled && started >= secondary {
                    secondary = started + self.parameters.sessions.refresh_interval;
                    if let Err(error) = self.expire_secondary_sessions(&mut worker, shutdown) {
                        if !shutdown.load(Ordering::Acquire) {
                            eprintln!("MongoDB secondary session expiry: {error}");
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            if started >= next {
                next = started + self.parameters.sessions.refresh_interval;
                if let Err(error) = self.refresh_sessions(&mut worker, None, Some(shutdown)) {
                    if !shutdown.load(Ordering::Acquire) {
                        eprintln!("MongoDB session refresh: {error}");
                    }
                }
            }
            std::thread::sleep(
                next.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
            );
        }
        Ok(())
    }

    fn cursor_sessions(&self) -> Result<std::collections::BTreeSet<crate::session::Id>> {
        let cursors = self
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        Ok(cursors
            .active
            .values()
            .filter_map(|cursor| cursor.session.as_ref())
            .chain(
                cursors
                    .pinned
                    .values()
                    .filter_map(|cursor| cursor.session.as_ref()),
            )
            .map(crate::session::Id::parent)
            .collect())
    }

    pub(crate) fn expire_secondary_sessions(
        &self,
        worker: &mut Worker,
        shutdown: &AtomicBool,
    ) -> Result<()> {
        let timeout = i64::from(self.parameters.sessions.timeout_minutes) * 60_000;
        let now = bson::DateTime::now().timestamp_millis();
        let check = || {
            if shutdown.load(Ordering::Acquire) {
                return Err(Error::new(
                    11600,
                    "InterruptedAtShutdown",
                    "interrupted at shutdown",
                ));
            }
            Ok(())
        };
        let expired = self.sessions.expire_secondary(
            &self.store,
            worker,
            bson::DateTime::from_millis(now.saturating_sub(timeout)),
            self.cursor_sessions()?,
            check,
        )?;
        self.cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
            .kill_sessions(|id| expired.contains(id));
        #[cfg(target_os = "linux")]
        if self.store.group().is_some() {
            self.sessions.forward_secondary(|batch| {
                check()?;
                relay::refresh_sessions(&self.store, worker, batch)
            })?;
        }
        Ok(())
    }

    fn refresh_sessions(
        &self,
        worker: &mut Worker,
        deadline: Option<Instant>,
        shutdown: Option<&AtomicBool>,
    ) -> Result<()> {
        if let Some(node) = self.store.replica.get() {
            node.participants.expire(Duration::from_secs(
                self.parameters.sessions.timeout_minutes.max(1) as u64 * 60,
            ))?;
        }
        let refreshed = self.sessions.refresh(
            &self.store,
            worker,
            self.parameters.sessions.timeout_minutes,
            bson::DateTime::now(),
            || {
                crate::read_metadata::check_deadline(deadline)?;
                if shutdown.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                    return Err(Error::new(
                        11600,
                        "InterruptedAtShutdown",
                        "interrupted at shutdown",
                    ));
                }
                Ok(())
            },
            || self.cursor_sessions(),
        )?;
        if let Some(node) = self.store.replica.get() {
            node.participants
                .interrupt(|id| refreshed.killed.contains(id))?;
        }
        self.cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
            .kill_sessions(|id| refreshed.killed.contains(id));
        refreshed.error.map_or(Ok(()), Err)
    }
}

pub struct Context {
    engine: Arc<Engine>,
    worker: Worker,
    replicated: Option<Box<(Arc<Engine>, Worker)>>,
    output_ack: Option<Document>,
    forwarded_time: Option<bson::Timestamp>,
    pub(crate) authentication: crate::authorization::Connection,
    pub(crate) endpoint: crate::router::Endpoint,
    pub(crate) close_without_reply: bool,
    embedded: Option<crate::operation::Connection>,
}

impl Context {
    pub fn new(engine: Arc<Engine>) -> Result<Self> {
        let worker = engine.store.attach_worker()?;
        Ok(Self {
            authentication: crate::authorization::Connection::new(engine.authentication().clone()),
            endpoint: crate::router::Endpoint::Member,
            close_without_reply: false,
            engine,
            worker,
            replicated: None,
            output_ack: None,
            forwarded_time: None,
            embedded: None,
        })
    }

    pub fn execute(&mut self, command: &Document, connection_id: i64) -> Document {
        self.execute_with_raw(command, None, false, connection_id)
    }

    pub(crate) fn execute_with_raw(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        has_document_sequences: bool,
        connection_id: i64,
    ) -> Document {
        self.close_without_reply = false;
        let embedded = match crate::operation::Connection::begin_embedded(
            &mut self.embedded,
            command,
            connection_id,
        ) {
            Ok(scope) => scope,
            Err(error) => return error.response(),
        };
        let _router = crate::router::Scope::enter(self.endpoint);
        self.authentication.begin(connection_id);
        let _authorization =
            match self
                .authentication
                .authorize(command, raw, &self.engine.store, &mut self.worker)
            {
                Ok(scope) => scope,
                Err(error) => return error.response(),
            };
        if self.engine.authentication().enabled {
            crate::operation::set_owner(crate::authorization::access::owner());
        }
        let injected = if let Some(controls) = &self.engine.test_commands {
            let control = controls.at(self.endpoint);
            match control.before(command, raw, has_document_sequences) {
                Ok(test_commands::Decision::Proceed(after)) => after,
                Ok(test_commands::Decision::Reply(reply)) => return reply,
                Ok(test_commands::Decision::Disconnect) => {
                    self.close_without_reply = true;
                    return Error::new(6, "HostUnreachable", "test connection closed").response();
                }
                Err(error) => return error.response(),
            }
        } else {
            None
        };
        let sample = self.engine.profiler.command(command);
        let candidate = self
            .engine
            .store
            .replica
            .get()
            .and_then(|node| node.sampler.begin(command));
        let mut reply = if self.engine.store.replica.get().is_some() {
            self.run_member_command(command, raw, has_document_sequences, connection_id)
        } else {
            self.run_command(command, raw, has_document_sequences, connection_id)
        };
        if let Some(injection) = injected {
            injection.finish(&mut reply);
        }
        if self.engine.authentication().enabled
            && command::command_name(command)
                .is_ok_and(|name| crate::authorization::AUTH_COMMANDS.contains(&name))
        {
            crate::operation::set_owner(self.authentication.owner());
        }
        if let Some(event) = sample {
            event.complete(&self.engine.store, &mut self.worker, command, &reply);
        }
        if let (Some(node), Some(ticket)) = (self.engine.store.replica.get(), candidate) {
            node.sampler.complete(ticket, command, &reply, &node.limits);
        }
        if let Some((component, level)) = self.engine.parameters.debug_component(command) {
            if let Ok(registry) = crate::operation::registry() {
                registry.logs.completed(
                    component,
                    level,
                    connection_id,
                    reply.get_f64("ok") == Ok(1.0),
                );
            }
        }
        if embedded.is_some() {
            self.embedded
                .as_ref()
                .expect("embedded scope has a connection")
                .completed(command, &reply);
        }
        reply
    }

    fn run_command(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        has_document_sequences: bool,
        connection_id: i64,
    ) -> Document {
        let _session_scope = crate::session_cache::Scope::new(Arc::clone(&self.engine.sessions));
        self.run_attached(command, raw, has_document_sequences, connection_id)
    }

    fn run_attached(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        has_document_sequences: bool,
        connection_id: i64,
    ) -> Document {
        let _scripts = crate::javascript::Scope::enter(self.engine.parameters.scripting);
        let _fusion =
            crate::deployment_stage::RankFusionScope::enter(self.engine.parameters.rank_fusion());
        let name = match command::command_name(command) {
            Ok(name) => name,
            Err(error) => return error.response(),
        };
        if name == "explain" {
            return self
                .explain(command, raw, has_document_sequences)
                .unwrap_or_else(|error| error.response());
        }
        if matches!(name, "mapReduce" | "mapreduce") {
            return map_reduce::execute(command, raw, has_document_sequences, Some(self))
                .unwrap_or_else(|e| e.response());
        }
        if name == "applyOps" {
            return apply_ops::execute(command, raw, has_document_sequences, Some(self))
                .unwrap_or_else(|e| e.response());
        }
        if name == "dbCheck" {
            return crate::storage::database_check::execute(
                &self.engine.store,
                &mut self.worker,
                &self.engine.parameters.limits,
                command,
                raw,
                has_document_sequences,
            )
            .unwrap_or_else(|error| error.response());
        }
        if crate::split_vector::handles(name) {
            return crate::split_vector::execute(
                &self.engine.store,
                &mut self.worker,
                command,
                raw,
                name,
                has_document_sequences,
            )
            .unwrap_or_else(|error| error.response());
        }
        if matches!(
            name,
            "configureQueryAnalyzer" | "setQuerySettings" | "removeQuerySettings"
        ) {
            return crate::query_controls::execute(
                command,
                raw,
                has_document_sequences,
                name,
                &self.engine.store,
                &mut self.worker,
            )
            .unwrap_or_else(|error| error.response());
        }
        if let Some((_, help)) = crate::storage::backup::COMMANDS
            .iter()
            .find(|(n, _)| *n == name)
        {
            return self
                .engine
                .store
                .backup_command(name, help, command, raw, has_document_sequences)
                .unwrap_or_else(|error| error.response());
        }
        if name == "compact" {
            if self.endpoint.routed() {
                return if command.get_bool("help") == Ok(true) {
                    doc! {"help":"help for: compact no help defined","ok":1.0}
                } else {
                    Error::new(
                        115,
                        "CommandNotSupported",
                        "compact not allowed through mongos",
                    )
                    .response()
                };
            }
            return self
                .engine
                .store
                .compact(&mut self.worker, command, raw, has_document_sequences)
                .unwrap_or_else(|error| error.response());
        }
        if name == "autoCompact" {
            return self
                .engine
                .store
                .auto_compact(command, raw)
                .unwrap_or_else(|error| error.response());
        }
        if let Some(&entry) = crate::storage::capped_conversion::COMMANDS
            .iter()
            .find(|(n, _)| *n == name)
        {
            return self
                .engine
                .store
                .capped_command(
                    &mut self.worker,
                    command,
                    raw,
                    has_document_sequences,
                    entry,
                )
                .unwrap_or_else(|error| error.response());
        }
        if name == "reIndex" {
            return self
                .engine
                .store
                .reindex(&mut self.worker, command, raw, has_document_sequences)
                .unwrap_or_else(|error| error.response());
        }
        if name == "setIndexCommitQuorum" {
            return crate::commit_quorum::execute(
                &self.engine.store,
                &mut self.worker,
                command,
                raw,
            )
            .unwrap_or_else(|error| error.response());
        }
        if crate::operation_command::handles(name) {
            return crate::operation_command::execute(
                command,
                raw,
                has_document_sequences,
                name,
                self.engine.parameters.sessions.enable_test_commands,
            )
            .and_then(|reply| self.engine.store.describe_backup(reply))
            .unwrap_or_else(|error| error.response());
        }
        if crate::feature_commands::COMMANDS
            .iter()
            .any(|(n, _, _)| *n == name)
        {
            return crate::feature_commands::execute(
                command,
                raw,
                name,
                has_document_sequences,
                Some((&self.engine.store, &mut self.worker)),
            )
            .unwrap_or_else(|error| error.response());
        }
        if let Some((_, help)) = crate::cluster_parameters::COMMANDS
            .iter()
            .find(|(n, _)| *n == name)
        {
            return crate::cluster_parameters::execute(
                command,
                raw,
                name,
                help,
                Some((&self.engine.store, &mut self.worker)),
            )
            .unwrap_or_else(|error| error.response());
        }
        if crate::authorization::AUTH_COMMANDS.contains(&name) {
            return self
                .authentication
                .execute(
                    command,
                    raw,
                    name,
                    Some((&self.engine.store, &mut self.worker)),
                )
                .unwrap_or_else(|error| error.response());
        }
        if crate::authorization::COMMANDS.contains(&name) {
            return crate::authorization::execute(
                command,
                raw,
                name,
                Some((
                    &self.engine.store,
                    &mut self.worker,
                    // User metadata is generated by the config member.
                    &self.engine.parameters.authentication,
                )),
            )
            .unwrap_or_else(|error| error.response());
        }
        if let Some(entry) = crate::server_admin::lookup(name) {
            return entry
                .execute(
                    command,
                    raw,
                    has_document_sequences,
                    Some((&self.engine, &mut self.worker)),
                )
                .unwrap_or_else(|error| error.response());
        }
        if crate::connection_diagnostic::handles(name)
            || (name == "testVersion2" && self.engine.parameters.sessions.enable_test_commands)
        {
            return crate::connection_diagnostic::execute(
                command,
                raw,
                has_document_sequences,
                name,
                &self.engine.parameters,
            )
            .and_then(|reply| {
                if name == "connectionStatus" {
                    self.authentication
                        .status(reply, &self.engine.store, &mut self.worker)
                } else {
                    Ok(reply)
                }
            })
            .unwrap_or_else(|error| error.response());
        }
        if matches!(name, "commitTransaction" | "abortTransaction") {
            return match raw {
                Some(raw) => crate::transaction_command::execute_raw(raw, name),
                None => crate::transaction_command::execute(command, name),
            }
            .unwrap_or_else(|error| error.response());
        }
        if matches!(
            name,
            "startSession"
                | "endSessions"
                | "refreshSessions"
                | "killSessions"
                | "killAllSessions"
                | "killAllSessionsByPattern"
        ) || (name == "refreshLogicalSessionCacheNow"
            && self.engine.parameters.sessions.enable_test_commands)
        {
            return self
                .session_command(command, name)
                .unwrap_or_else(|error| error.response());
        }
        if matches!(name, "hello" | "isMaster" | "ismaster" | "ping") {
            let mut response = command::execute(command, connection_id);
            if name != "ping" && response.get_f64("ok") == Ok(1.0) {
                response.insert(
                    "logicalSessionTimeoutMinutes",
                    self.engine.parameters.sessions.timeout_minutes,
                );
                if let Err(error) = self.authentication.hello(
                    command,
                    &mut response,
                    &self.engine.store,
                    &mut self.worker,
                ) {
                    return error.response();
                }
            }
            return response;
        }
        if !matches!(
            name,
            "bulkWrite"
                | "findAndModify"
                | "findandmodify"
                | "create"
                | "collMod"
                | "insert"
                | "update"
                | "find"
                | "count"
                | "distinct"
                | "aggregate"
                | "getMore"
                | "killCursors"
                | "delete"
                | "listCollections"
                | "listDatabases"
                | "validate"
                | "validateDBMetadata"
                | "dbHash"
                | "dbhash"
                | "dbStats"
                | "dbstats"
                | "collStats"
                | "collstats"
                | "filemd5"
                | "dataSize"
                | "datasize"
                | "listIndexes"
                | "createIndexes"
                | "dropIndexes"
                | "planCacheClear"
                | "planCacheClearFilters"
                | "planCacheListFilters"
                | "planCacheSetFilter"
                | "drop"
                | "dropDatabase"
                | "renameCollection"
        ) {
            return command::execute_with_raw(command, raw, has_document_sequences, connection_id);
        }
        let collection_read = matches!(
            name,
            "find" | "aggregate" | "count" | "distinct" | "getMore"
        );
        let cache_command = matches!(
            name,
            "planCacheClear"
                | "planCacheClearFilters"
                | "planCacheListFilters"
                | "planCacheSetFilter"
        );
        let legacy_read =
            cache_command || matches!(name, "filemd5" | "dbHash" | "dbhash" | "validate");
        let prepared_metadata = collection_read || legacy_read || name == "validateDBMetadata";
        let prepared = if prepared_metadata {
            let parse = || {
                let fields = match raw {
                    Some(raw) => crate::request_fields::Fields::raw(
                        bson::RawDocument::from_bytes(raw)
                            .map_err(|error| Error::bad_value(error.to_string()))?,
                    )?,
                    None => crate::request_fields::Fields::borrowed(command),
                };
                if legacy_read {
                    crate::request_metadata::parse_legacy(&fields)
                } else {
                    crate::request_metadata::parse(&fields)
                }
            };
            match parse() {
                Ok(request) => Some(request),
                Err(error) => return error.response(),
            }
        } else {
            None
        };
        let (prepared_command, session) = match prepared {
            Some(request) => (Some(request.command), request.session),
            None => match crate::session::Metadata::parse(command) {
                Ok(session) => (None, session),
                Err(error) => return error.response(),
            },
        };
        let original_command = command;
        let command = prepared_command
            .as_ref()
            .filter(|_| name != "distinct")
            .unwrap_or(command);
        if prepared_metadata {
            let validation = crate::request_metadata::api(command)
                .and_then(|_| validate_api(command))
                .and_then(|_| crate::read_metadata::command_preference(command, raw));
            if let Err(error) = validation {
                return error.response();
            }
        }
        let help = if matches!(name, "distinct" | "findAndModify" | "findandmodify") {
            crate::distinct::help_requested(command)
        } else if cache_command || name == "count" {
            crate::plan_cache_clear::help_requested(command)
        } else {
            Ok(false)
        };
        help.and_then(|help| {
            if name == "aggregate" && command.get_array("pipeline").is_ok_and(|values| values.iter().any(|stage| stage.as_document().is_some_and(|stage| stage.contains_key("$currentOp")))) {
                crate::request_metadata::api(command)?;
            } else {
                validate_api(command)?;
            }
            if !prepared_metadata {
                crate::session::routing(command)?;
            }
            // Typed commands initialize session semantics after their IDL
            // fields. Legacy commands do so before their run-time parsers.
            if !matches!(name, "find" | "insert" | "update" | "delete" | "dataSize" | "datasize"
                | "dbStats" | "dbstats" | "collStats" | "collstats" | "listDatabases"
                | "validateDBMetadata"
                | "aggregate" | "listCollections" | "listIndexes" | "createIndexes" | "dropIndexes"
                | "create" | "collMod" | "drop" | "dropDatabase") {
                session.validate(name)?;
            }
            if cache_command {
                crate::plan_cache_clear::validate_namespace_prefix(command)?;
            }
            if help {
                if matches!(name, "findAndModify" | "findandmodify") {
                    return Ok(crate::find_modify::help());
                }
                if name == "distinct" {
                    return Ok(doc! {"help": "help for: distinct { distinct : 'collection name' , key : 'a.b' , query : {} }", "ok": 1.0});
                }
                if cache_command && name != "planCacheClear" {
                    let message = crate::plan_cache::filters::help(name);
                    return Ok(doc! { "help": format!("help for: {name} {message}"), "ok": 1.0 });
                }
                let help = if name == "count" {
                    "help for: count count objects in collection"
                } else {
                    "help for: planCacheClear Drops one or all plan cache entries in a collection."
                };
                return Ok(doc! { "ok": 1.0, "help": help });
            }
            let mut result = self.dispatch(command, name, raw)?;
            if name == "aggregate" && result.contains_key("explainVersion")
                && result.get_document("command").is_ok_and(|c|c.contains_key("$db")) {
                // The echoed command contains even those null metadata
                // fields that the operation's IDL parser ignores.
                result.insert("command", original_command);
            }
            Ok(result)
        })
        .unwrap_or_else(|error| error.response())
    }

    fn session_command(&mut self, command: &Document, name: &str) -> Result<Document> {
        let mut request = crate::session_command::Request::parse(command, name)?;
        if request.help {
            return Ok(crate::session_command::help(name));
        }
        crate::read_metadata::check_deadline(request.deadline)?;
        match name {
            "startSession" => {
                let id = crate::session::Id::new();
                self.engine.sessions.touch(&id, bson::DateTime::now())?;
                return Ok(
                    doc! {"id":id.to_client(),"timeoutMinutes":self.engine.parameters.sessions.timeout_minutes,"ok":1.0},
                );
            }
            "endSessions" => self.engine.sessions.end(request.ids)?,
            "killSessions" | "killAllSessions" | "killAllSessionsByPattern" => {
                request.resolve_roles(&self.engine.store, &mut self.worker)?;
                crate::read_metadata::check_deadline(request.deadline)?;
                self.engine.sessions.interrupt(|id| request.kills(id))?;
                if let Some(node) = self.engine.store.replica.get() {
                    node.participants.interrupt(|id| request.kills(id))?;
                }
                self.engine
                    .cursors
                    .lock()
                    .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?
                    .kill_sessions(|id| request.kills(id));
            }
            "refreshSessions" => {
                for id in request.ids {
                    crate::read_metadata::check_deadline(request.deadline)?;
                    self.engine.sessions.touch(&id, bson::DateTime::now())?;
                }
            }
            "refreshLogicalSessionCacheNow" => {
                if let Err(error) =
                    self.engine
                        .refresh_sessions(&mut self.worker, request.deadline, None)
                {
                    if error.code != 11000 {
                        return Err(error);
                    }
                }
            }
            _ => unreachable!(),
        }
        Ok(doc! {"ok":1.0})
    }

    fn dispatch(&mut self, command: &Document, name: &str, raw: Option<&[u8]>) -> Result<Document> {
        if matches!(
            name,
            "insert" | "update" | "delete" | "findAndModify" | "findandmodify" | "createIndexes"
        ) {
            if let (Ok(db), Ok(collection)) = (command.get_str("$db"), command.get_str(name)) {
                crate::profiler::writable(db, collection)?;
            }
        }
        match name {
            "bulkWrite" => self.bulk_write(command),
            "findAndModify" | "findandmodify" => self.find_modify(command),
            "create" => self.create_namespace(command),
            "collMod" => self.modify_namespace(command),
            "insert" | "update" | "delete" => self.ordinary_write(command, name),
            "find" => self.find(command, raw, None),
            "count" => self.count(command, raw),
            "distinct" => self.distinct(command, raw),
            "filemd5" => {
                crate::filemd5::execute(&self.engine.store, &mut self.worker, command, raw)
            }
            "aggregate" => self.aggregate(command, raw, None),
            "getMore" => self.get_more(command, raw),
            "killCursors" => self.kill_cursors(command),
            "listCollections" => self.list_collections(command),
            "listDatabases" => {
                let request = crate::database_listing::Request::parse(
                    command,
                    &self.engine.store.expression_context().for_query(),
                )?;
                if request.help {
                    Ok(crate::database_listing::help())
                } else {
                    self.engine.store.list_databases(&mut self.worker, &request)
                }
            }
            "validate" => self.engine.store.validate(&mut self.worker, command, raw),
            "validateDBMetadata" => {
                self.engine
                    .store
                    .validate_db_metadata(&mut self.worker, command, raw)
            }
            "dbHash" | "dbhash" => self
                .engine
                .store
                .database_hash(&mut self.worker, command, raw),
            "dbStats" | "dbstats" => {
                let request = crate::database_stats::Request::parse(command)?;
                if request.help {
                    Ok(crate::database_stats::help())
                } else {
                    self.engine.store.database_stats(&mut self.worker, &request)
                }
            }
            "collStats" | "collstats" => {
                let request = crate::collection_stats::Request::parse(command)?;
                if request.help {
                    Ok(crate::collection_stats::help())
                } else {
                    self.engine
                        .store
                        .collection_stats(&mut self.worker, &request)
                }
            }
            "dataSize" | "datasize" => {
                let request = crate::data_size::Request::parse(command)?;
                if request.help {
                    Ok(crate::data_size::help())
                } else {
                    self.engine.store.data_size(&mut self.worker, &request)
                }
            }
            "listIndexes" => self.list_indexes(command),
            "createIndexes" => {
                let request = crate::index_command::Create::parse(command)?;
                let db = string(command, "$db")?;
                crate::router::register(&self.engine.store, &mut self.worker, db)?;
                if request.specs.is_empty() {
                    return Err(Error::bad_value(
                        "Must specify at least one index to create",
                    ));
                }
                crate::router::peer::IndexChange::Create(&request).execute(
                    &self.engine.store,
                    &mut self.worker,
                    db,
                    command,
                    raw,
                )
            }
            "dropIndexes" => {
                let request = crate::index_command::Drop::parse(command)?;
                crate::router::peer::IndexChange::Drop(&request).execute(
                    &self.engine.store,
                    &mut self.worker,
                    string(command, "$db")?,
                    command,
                    raw,
                )
            }
            "planCacheClear"
            | "planCacheClearFilters"
            | "planCacheListFilters"
            | "planCacheSetFilter" => self.plan_cache_command(name, command, raw),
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

    fn distinct(&mut self, command: &Document, raw: Option<&[u8]>) -> Result<Document> {
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::session_cache::check_interrupt()?;
        let deferred_concern = crate::read_metadata::distinct_concern_is_null(command, raw)?;
        if !deferred_concern {
            crate::read_metadata::collection_concern(command, "distinct", raw)?;
        }
        let target = crate::distinct::target(command)?;
        let database = string(command, "$db")?;
        crate::query_settings::lookup(&self.engine.store, command, false)?;
        let aggregation_context = self
            .engine
            .store
            .expression_context()
            .with_database(database);
        let context = aggregation_context.for_query();
        if self.endpoint.routed() {
            if let crate::index_catalog::Target::Name(name) = &target {
                if let Some(values) = crate::distinct::Request::distributed(
                    &self.engine.store,
                    &mut self.worker,
                    (database, name),
                    command,
                    &context,
                    raw,
                )? {
                    if deferred_concern {
                        crate::read_metadata::collection_concern(command, "distinct", raw)?;
                    }
                    return Ok(doc! {"values":values,"ok":1.0});
                }
            }
        }
        let (values, is_view) = self.engine.store.read_transaction(&mut self.worker, |tx| {
            if let crate::index_catalog::Target::Name(name) = &target {
                if let Some(view) = tx.view_definition(database, name)? {
                    let _default = view.ordering()?.enter();
                    let request = crate::distinct::Request::parse(command, &context, raw)?;
                    if request.requires_text_index() {
                        tx.text_entry(database, name)?;
                    }
                    return request
                        .execute_view(tx, database, name, command, &aggregation_context)
                        .map(|values| (values, true));
                }
            }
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
            let _default = collection
                .as_deref()
                .map(|name| tx.namespace_ordering(database, name))
                .transpose()?
                .unwrap_or_default()
                .enter();
            let request = crate::distinct::Request::parse(command, &context, raw)?;
            if collection.is_none() && request.requires_text_index() {
                if let crate::index_catalog::Target::Name(name) = &target {
                    tx.text_entry(database, name)?;
                }
            }
            request
                .execute(tx, database, collection.as_deref())
                .map(|values| (values, false))
        })?;
        Ok(doc! {"values": values, "ok": if is_view {Bson::Int32(1)} else {Bson::Double(1.0)}})
    }

    fn count(&mut self, command: &Document, raw: Option<&[u8]>) -> Result<Document> {
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::session_cache::check_interrupt()?;
        crate::read_metadata::collection_concern(command, "count", raw)?;
        let target = crate::count::target(command)?;
        let database = string(command, "$db")?;
        if crate::router::unregistered(database) {
            let context = self.engine.store.expression_context().for_count_query();
            crate::count::Request::parse(command, &context)?;
            return Ok(doc! {"shards":{}, "n":0, "ok":1.0});
        }
        let aggregation_context = self
            .engine
            .store
            .expression_context()
            .with_database(database)
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        let context = aggregation_context.for_query();
        if self.endpoint.routed() {
            if let crate::index_catalog::Target::Name(name) = &target {
                if let Some(result) = crate::count::Request::distributed(
                    &self.engine.store,
                    &mut self.worker,
                    (database, name),
                    command,
                    &aggregation_context.for_count_query(),
                )? {
                    return Ok(result);
                }
            }
        }
        let (count, is_view, skip) =
            self.engine.store.read_transaction(&mut self.worker, |tx| {
                if let crate::index_catalog::Target::Name(name) = &target {
                    if let Some(view) = tx.view_definition(database, name)? {
                        let _default = view.ordering()?.enter();
                        let mut request = crate::count::Request::parse_view(command, &context)?;
                        let skip = request.route();
                        return request
                            .execute_view(tx, database, name, command, &aggregation_context)
                            .map(|count| (count, true, skip));
                    }
                }
                let collection = tx.resolve_collection_name(database, &target)?;
                let _default = collection
                    .as_deref()
                    .map(|name| tx.namespace_ordering(database, name))
                    .transpose()?
                    .unwrap_or_default()
                    .enter();
                let context = aggregation_context.for_count_query();
                let mut request = crate::count::Request::parse(command, &context)?;
                let skip = request.route();
                request
                    .execute(tx, database, collection.as_deref())
                    .map(|count| (count, false, skip))
            })?;
        let count = i64::try_from(count)
            .map_err(|_| Error::new(15, "Overflow", "count exceeds signed 64-bit range"))?;
        if self.endpoint.routed() {
            return Ok(
                doc! {"shards":{"config":crate::capped::number(count)},"n":crate::capped::number(count.saturating_sub(skip as i64).max(0)),"ok":1.0},
            );
        }
        let count = i32::try_from(count)
            .map(Bson::Int32)
            .unwrap_or(Bson::Int64(count));
        Ok(doc! {"n": count, "ok": if is_view {Bson::Int32(1)} else {Bson::Double(1.0)}})
    }

    fn plan_cache_command(
        &mut self,
        name: &str,
        command: &Document,
        raw: Option<&[u8]>,
    ) -> Result<Document> {
        use crate::plan_cache_clear::Request;
        let request = Request::parse(command, raw)?;
        crate::operation::set_deadline(request.deadline);
        crate::session_cache::check_interrupt()?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .for_query();
        self.engine.store.transaction(&mut self.worker, |tx| {
            let namespace = tx.plan_cache_namespace(request.database, request.collection)?;
            crate::plan_cache::filters::execute(tx, name, command, namespace, &context)
        })
    }

    fn drop_database(&mut self, command: &Document) -> Result<Document> {
        crate::ddl_request::fields(
            command,
            "dropDatabase",
            &["dropDatabase", "writeConcern", "maxTimeMS"],
        )?;
        crate::ddl_request::drop_database_type(command)?;
        crate::session::validate(command)?;
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::write_concern::parse(command)?;
        drop_database_parameter(command.get("dropDatabase"))?;
        let database = string(command, "$db")?;
        if database == "local" && self.engine.store.replica.get().is_some() {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Cannot drop 'local' database while replication is active",
            ));
        }
        if database == "admin" {
            return Err(Error::new(
                20,
                "IllegalOperation",
                if self.endpoint.routed() {
                    "Cannot drop the admin database"
                } else {
                    "dropping the admin database is prohibited"
                },
            ));
        }
        let versions = self.engine.profiler.drop_database(database, || {
            self.engine.store.transaction(&mut self.worker, |tx| {
                let versions = tx.dropped_versions(database)?;
                tx.drop_database(database)?;
                Ok(versions)
            })
        })?;
        if self.engine.store.config_server() {
            if let Some(node) = self.engine.store.replica.get() {
                node.observed.dropped(versions);
            }
        }
        Ok(doc! { "ok": 1.0 })
    }

    fn drop_collection(&mut self, command: &Document) -> Result<Document> {
        crate::ddl_request::fields(
            command,
            "drop",
            &["drop", "writeConcern", "readConcern", "maxTimeMS", "help"],
        )?;
        let collection = crate::ddl_request::collection(command, "drop")?;
        crate::session::validate(command)?;
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        for key in ["readConcern", "help"] {
            if key == "readConcern"
                && crate::read_metadata::write_time_bound(command, "drop").is_some()
            {
                continue;
            }
            if command.contains_key(key) {
                return Err(Error::unsupported(format!(
                    "drop option {key} is not implemented"
                )));
            }
        }
        crate::write_concern::parse(command)?;
        let database = string(command, "$db")?;
        self.engine
            .profiler
            .drop_collection(database, collection, || {
                self.engine.store.transaction(&mut self.worker, |tx| {
                    tx.drop_namespace(database, collection)
                })
            })
    }

    fn rename_collection(&mut self, command: &Document) -> Result<Document> {
        let request = crate::ddl_request::Rename::parse(command)?;
        if string(command, "$db")? != "admin" {
            return Err(Error::new(
                13,
                "Unauthorized",
                "renameCollection may only run against the admin database",
            ));
        }
        for (kind, (db, name)) in [("source", request.source), ("target", request.target)] {
            if name == crate::profiler::COLLECTION {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    format!("error with {kind} namespace: cannot write to {db}.{name}"),
                ));
            }
        }
        self.engine.store.transaction(&mut self.worker, |tx| {
            tx.check_rename_target(request.source, request.target, request.drop_target)?;
            tx.rename_collection(request.source, request.target, request.drop_target)
        })?;
        Ok(doc! { "ok": 1.0 })
    }

    fn list_collections(&mut self, command: &Document) -> Result<Document> {
        crate::read_metadata::generic(command)?;
        validate_fields(
            command,
            &[
                "listCollections",
                "filter",
                "nameOnly",
                "authorizedCollections",
                "cursor",
                "readConcern",
                "writeConcern",
                "maxTimeMS",
                "help",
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
        crate::session::validate(command)?;
        for key in ["readConcern", "writeConcern", "maxTimeMS", "help"] {
            if command.contains_key(key) {
                return Err(Error::unsupported(format!(
                    "listCollections option {key} is not implemented"
                )));
            }
        }
        let store = &self.engine.store;
        let snapshot = if let Some(local) = store.member_local().filter(|_| database == "local") {
            // Page over a single filtered catalog even though oplog metadata
            // and private collections have independent durability domains.
            let mut snapshot = crate::catalog::SnapshotWriter::new()?;
            store.read_transaction(&mut self.worker, |tx| {
                tx.append_collections(database, filter, name_only, &mut snapshot)
            })?;
            let mut worker = local.attach_worker()?;
            local.read_transaction(&mut worker, |tx| {
                tx.append_collections(database, filter, name_only, &mut snapshot)
            })?;
            snapshot.finish()?
        } else {
            store.read_transaction(&mut self.worker, |tx| {
                tx.list_collections(database, filter, name_only)
            })?
        };
        let mut cursor = Cursor {
            diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
            database: database.into(),
            collection: "$cmd.listCollections".into(),
            api: command::ApiParameters::from_validated(command),
            collation: crate::collation::current(),
            session: crate::session::Metadata::parse(command)?.id,
            generation: None,
            identifier: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            remaining_time: None,
            touched: Instant::now(),
        };
        let (batch, more) = self.page(&mut cursor, batch_size)?;
        self.first_batch(cursor, batch, more)
    }

    fn list_indexes(&mut self, command: &Document) -> Result<Document> {
        let request = crate::index_catalog::Request::parse(command)?;
        let database = string(command, "$db")?;
        crate::router::register(&self.engine.store, &mut self.worker, database)?;
        let (collection, snapshot, logical_series) =
            self.engine.store.read_transaction(&mut self.worker, |tx| {
                tx.list_indexes(database, &request.target, request.build_info)
            })?;
        let mut cursor = Cursor {
            diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
            database: database.into(),
            collection,
            api: command::ApiParameters::from_validated(command),
            collation: crate::collation::current(),
            session: crate::session::Metadata::parse(command)?.id,
            generation: None,
            identifier: None,
            source: CursorSource::Catalog { snapshot },
            remaining: None,
            skip: 0,
            remaining_time: None,
            touched: Instant::now(),
        };
        let (mut batch, more) = self.page(&mut cursor, request.batch_size)?;
        for row in &mut batch {
            let spec = if request.build_info {
                row.get_document_mut("spec")
                    .expect("index build information")
            } else {
                row
            };
            if logical_series {
                crate::timeseries::index::first_batch(spec);
            } else if crate::geo::index::geographic(spec) {
                crate::geo::index::first_batch(spec)?;
            } else if crate::text_search::catalog::is_text(spec) {
                crate::text_search::catalog::first_batch(spec);
            } else if spec.get_str("name") != Ok("_id_") && spec.get_bool("clustered") != Ok(true) {
                *spec = crate::index_spec::normalize(spec)?;
            }
            if !logical_series {
                crate::timeseries::index::physical_reply(spec);
            }
        }
        self.first_batch(cursor, batch, more)
    }

    /// Insert consecutive documents in bounded transactions. A rolled-back
    /// group retries its prepared documents in order, preserving generated
    /// identifiers. Only a reported item error can stop an ordered write.
    fn insert_documents<'a>(
        &mut self,
        namespace: (&str, &str),
        ordered: bool,
        documents: impl Iterator<Item = (usize, &'a Document)>,
        bypass: bool,
        bypass_validation: bool,
        mut report: impl FnMut(usize, Result<()>),
    ) -> Result<bool> {
        let (database, collection) = namespace;
        let mut documents = documents.peekable();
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
            if group.len() > 1
                && self.engine.store.insert_group(
                    &mut self.worker,
                    database,
                    collection,
                    &group,
                    bypass_validation,
                )?
            {
                for (index, _) in &group {
                    report(*index, Ok(()));
                }
                group.clear();
            }
            for entry in &group {
                let index = entry.0;
                match self.engine.store.insert_group(
                    &mut self.worker,
                    database,
                    collection,
                    std::slice::from_ref(entry),
                    bypass_validation,
                ) {
                    Ok(_) => {
                        report(index, Ok(()));
                    }
                    Err(error) => {
                        if matches!(error.code, 50 | 11600) {
                            return Err(error);
                        }
                        if error.code == 11601 {
                            return Err(Error::new(
                                11601,
                                "Interrupted",
                                "operation was interrupted",
                            ));
                        }
                        report(index, Err(error));
                        if ordered {
                            return Ok(false);
                        }
                    }
                }
            }
            if let Some((index, error)) = preparation_error {
                report(index, Err(error));
                if ordered {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn insert(&mut self, command: &Document) -> Result<Document> {
        let write_request::Request {
            database,
            collection,
            documents,
            ordered,
            bypass_timestamps: bypass,
            bypass_validation,
            acknowledged,
            ..
        } = write_request::Request::parse(command, "insert")?;
        crate::router::register(&self.engine.store, &mut self.worker, database)?;
        if let Some(result) = self.engine.store.insert_measurements(
            &mut self.worker,
            database,
            collection,
            &documents,
            ordered,
        )? {
            if !acknowledged {
                return write_response(0, Vec::new(), None);
            }
            let errors = result
                .errors
                .into_iter()
                .enumerate()
                .map(|(n, (i, e))| write_error(i, e, n))
                .collect();
            return write_response(result.inserted, errors, None);
        }
        let mut inserted = 0;
        let mut errors = Vec::new();
        self.insert_documents(
            (database, collection),
            ordered,
            documents.into_iter().enumerate(),
            bypass,
            bypass_validation,
            |index, result| match result {
                Ok(()) => inserted += 1,
                Err(error) => errors.push(write_error(index, error, errors.len())),
            },
        )?;
        if acknowledged {
            write_response(inserted, errors, None)
        } else {
            write_response(0, Vec::new(), None)
        }
    }

    fn find_modify(&mut self, command: &Document) -> Result<Document> {
        let request = crate::find_modify::Request::parse(command)?;
        crate::operation::set_deadline(request.deadline);
        crate::router::register(&self.engine.store, &mut self.worker, request.database)?;
        self.engine.store.await_write_access()?;
        if let Some(target) = self.engine.store.write_series(
            &mut self.worker,
            request.database,
            request.collection,
        )? {
            let _default = target.ordering.enter();
            return request.find_measurement(&self.engine.store, &mut self.worker, target);
        }
        if request.upsert {
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_collection(request.database, request.collection)
            })?;
        }
        let _default = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, request.database, Some(request.collection))?
            .enter();
        let mut prepared = request.prepare(&self.engine.store)?;
        let applied = prepared.execute(&self.engine.store, &mut self.worker)?;
        prepared.finish(applied)
    }

    fn update(&mut self, command: &Document) -> Result<Document> {
        let request = write_request::Request::parse(command, "update")?;
        crate::router::register(&self.engine.store, &mut self.worker, request.database)?;
        let write_request::Request {
            database,
            collection,
            ordered,
            strict,
            acknowledged,
            ..
        } = request;
        self.engine.store.await_write_access()?;
        let _default = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, database, Some(collection))?
            .enter();
        let mut count = 0;
        let mut modified = 0i64;
        // The reference reports malformed stage names/shapes as command errors
        // after batch execution, even when ordered execution stopped earlier.
        let pipeline_error = request.statements.iter().find_map(|statement| {
            statement.document.get_array("u").ok().and_then(|stages| {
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
            .with_api_strict(strict);
        for (index, statement) in request.statements.iter().enumerate() {
            let _scripts = crate::javascript::Scope::enter(self.engine.parameters.scripting);
            let multi = statement.multi;
            let upsert = statement.upsert;
            let write = request.write(statement);
            let statement = statement.document;
            // The server converts each update entry to an execution request
            // outside its write-error handler. Earlier writes remain committed.
            if multi && statement.get_document("sort").is_ok() {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "Cannot specify sort with multi=true",
                ));
            }
            let _timer = crate::server_admin::WriteTimer::start(database, collection);
            let sample = self.engine.profiler.begin(database, collection, "update");
            let operation: Result<_> = (|| {
                let _phase = crate::operation::PhaseScope::enter(
                    "update",
                    database,
                    collection,
                    crate::operation_statement::ordinary(statement, true, multi, upsert),
                )?;
                if let Some((matched, modified)) =
                    write.measurements(&self.engine.store, &mut self.worker, &context, false)?
                {
                    return Ok((matched, modified, None));
                }
                if upsert {
                    self.engine.store.transaction(&mut self.worker, |tx| {
                        tx.create_collection(database, collection)
                    })?;
                }
                let mut prepared = write.prepare(&self.engine.store, &context)?;
                if !multi {
                    let applied = prepared.execute_write(&self.engine.store, &mut self.worker)?;
                    return Ok((
                        i64::from(applied.matched || applied.inserted.is_some()),
                        i64::from(applied.modified),
                        applied.inserted,
                    ));
                }
                let mut cursor = self
                    .engine
                    .store
                    .read_transaction(&mut self.worker, |tx| prepared.write_cursor(tx))?;
                let mut matched = 0i64;
                let mut changed = 0i64;
                loop {
                    let step = prepared.update_multi(
                        &self.engine.store,
                        &mut self.worker,
                        &mut cursor,
                        upsert && matched == 0,
                    )?;
                    let Some(step) = step else {
                        break;
                    };
                    if let Some(id) = step.inserted {
                        return Ok((1, 0, Some(id)));
                    }
                    matched += 1;
                    changed += i64::from(step.modified);
                }
                Ok((matched, changed, None))
            })();
            if let Some(event) = sample {
                let stats=operation.as_ref().map(|(matched,modified,id)|{
                    let upserted=i64::from(id.is_some());
                    doc!{"nMatched":crate::capped::number(matched-upserted),"nModified":crate::capped::number(*modified),"nUpserted":crate::capped::number(upserted)}
                }).map_err(Clone::clone);
                event.statement(
                    &self.engine.store,
                    &mut self.worker,
                    crate::operation_statement::ordinary(statement, true, multi, upsert),
                    stats,
                );
            }
            match operation {
                Ok((matched, changed, id)) => {
                    count += matched;
                    modified += changed;
                    if let Some(id) = id {
                        inserted.push(doc! { "index": index as i32, "_id": id });
                    }
                }
                Err(error) => {
                    if matches!(error.code, 50 | 11600) {
                        return Err(error);
                    }
                    if error.code == 11601 {
                        return Err(Error::new(
                            11601,
                            "Interrupted",
                            "operation was interrupted",
                        ));
                    }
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
        if !acknowledged {
            return write_response(0, Vec::new(), Some((0, Vec::new())));
        }
        write_response(count, errors, Some((modified, inserted)))
    }

    fn delete(&mut self, command: &Document) -> Result<Document> {
        let request = write_request::Request::parse(command, "delete")?;
        crate::router::register(&self.engine.store, &mut self.worker, request.database)?;
        let write_request::Request {
            database,
            collection,
            ordered,
            strict,
            acknowledged,
            ..
        } = request;
        self.engine.store.await_write_access()?;
        let _default = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, database, Some(collection))?
            .enter();
        let context = self
            .engine
            .store
            .expression_context()
            .with_api_strict(strict);
        let mut removed = 0;
        let mut errors = Vec::new();
        for (index, deletion) in request.statements.iter().enumerate() {
            let _scripts = crate::javascript::Scope::enter(self.engine.parameters.scripting);
            let _timer = crate::server_admin::WriteTimer::start(database, collection);
            let sample = self.engine.profiler.begin(database, collection, "remove");
            let operation: Result<_> = (|| {
                let statement = deletion.document;
                let _phase = crate::operation::PhaseScope::enter(
                    "remove",
                    database,
                    collection,
                    crate::operation_statement::ordinary(statement, false, deletion.multi, false),
                )?;
                let write = request.write(deletion);
                if let Some((removed, _)) =
                    write.measurements(&self.engine.store, &mut self.worker, &context, false)?
                {
                    return Ok(removed);
                }
                let mut prepared = write.prepare(&self.engine.store, &context)?;
                let plan = self
                    .engine
                    .store
                    .read_transaction(&mut self.worker, |tx| prepared.write_cursor(tx))?;
                let mut cursor = prepared.delete_cursor(plan, !deletion.multi)?;
                let mut count = 0;
                loop {
                    let progress = cursor.advance(
                        &self.engine.store,
                        &mut self.worker,
                        database,
                        collection,
                    )?;
                    count += progress.deleted as i64;
                    if progress.done {
                        break;
                    }
                    std::thread::yield_now();
                }
                Ok(count)
            })();
            if let Some(event) = sample {
                let stats = operation
                    .as_ref()
                    .map(|count| doc! {"ndeleted":crate::capped::number(*count)})
                    .map_err(Clone::clone);
                event.statement(
                    &self.engine.store,
                    &mut self.worker,
                    crate::operation_statement::ordinary(
                        deletion.document,
                        false,
                        deletion.multi,
                        false,
                    ),
                    stats,
                );
            }
            match operation {
                Ok(count) => removed += count,
                Err(error) => {
                    if matches!(error.code, 50 | 11600) {
                        return Err(error);
                    }
                    if error.code == 11601 {
                        return Err(Error::new(
                            11601,
                            "Interrupted",
                            "operation was interrupted",
                        ));
                    }
                    errors.push(write_error(index, error, errors.len()));
                    if ordered {
                        break;
                    }
                }
            }
        }
        if acknowledged {
            write_response(removed, errors, None)
        } else {
            write_response(0, Vec::new(), None)
        }
    }

    fn aggregate(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        outer: Option<&crate::explain::Request>,
    ) -> Result<Document> {
        crate::ddl_request::read_fields(
            command,
            "aggregate",
            &[
                "aggregate",
                "pipeline",
                "cursor",
                "explain",
                "allowDiskUse",
                "bypassDocumentValidation",
                "hint",
                "let",
                "collation",
                "readConcern",
                "writeConcern",
                "maxTimeMS",
                "help",
            ],
        )?;
        let database = string(command, "$db")?;
        let collection = match command.get("aggregate") {
            Some(Bson::String(name)) => Some(name.as_str()),
            Some(value) if crate::compare::rank(value) == 10 => {
                if crate::compare::compare(value, &Bson::Int32(1))? != std::cmp::Ordering::Equal {
                    return Err(Error::bad_value(
                        "Invalid command format: the 'aggregate' field must specify a collection name or 1",
                    ));
                }
                None
            }
            value => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "collection name has invalid type {}",
                        command::bson_type_name(value.unwrap_or(&Bson::Null))
                    ),
                ))
            }
        };
        let empty = Document::new();
        let mut values = None;
        let mut batch_size = None;
        let mut bypass_validation = false;
        let mut hint = Hint::None;
        let mut variables = &empty;
        let mut collation = None;
        // IDL checks each supplied field before validating the collation
        // contents or parsing pipeline stages. Preserve request field order.
        for (field, value) in command {
            match field.as_str() {
                Some("maxTimeMS") => {
                    crate::read_deadline::idl("aggregate", value)?;
                }
                Some("pipeline") => {
                    let stages = value.as_array().ok_or_else(|| {
                        Error::new(14, "TypeMismatch", "A pipeline must be an array of objects")
                    })?;
                    if stages.iter().any(|value| value.as_document().is_none()) {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            "Each element of the 'pipeline' array must be an object",
                        ));
                    }
                    values = Some(stages);
                }
                Some("explain") if command.get_bool("apiStrict") == Ok(true) => {
                    return Err(Error::new(
                        323,
                        "APIStrictError",
                        "BSON field 'aggregate.explain' is not allowed with apiStrict:true.",
                    ));
                }
                Some("allowDiskUse") if !matches!(value, Bson::Boolean(_)) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Field 'allowDiskUse' should be a boolean value, but found: {}",
                            command::bson_type_name(value)
                        ),
                    ));
                }
                Some("explain") => {
                    if !matches!(value, Bson::Boolean(_)) {
                        return Err(type_error(field, "boolean"));
                    }
                }
                Some("bypassDocumentValidation") => {
                    bypass_validation = crate::write_concern::safe_bool(
                        "aggregate.bypassDocumentValidation",
                        value,
                        "int, bool, decimal, long, double",
                    )?
                    .unwrap_or(false);
                }
                Some("cursor") => {
                    let options = value.as_document().ok_or_else(|| {
                        Error::new(
                            14,
                            "TypeMismatch",
                            "cursor field must be missing or an object",
                        )
                    })?;
                    batch_size = Some(cursor_batch_size(options, 101)?);
                }
                Some("hint") => {
                    hint = Hint::parse(Some(value)).map_err(|mut error| {
                        if error.message == b"hint must be a string or an object" {
                            error.message[0] = b'H';
                        }
                        error
                    })?
                }
                Some("let") => {
                    variables = match value {
                        Bson::Document(spec) => spec,
                        Bson::Null | Bson::Undefined => &empty,
                        _ => {
                            return Err(crate::ddl_request::wrong_type(
                                "aggregate.let",
                                value,
                                "object",
                            ))
                        }
                    };
                }
                Some("readConcern")
                    if !matches!(value, Bson::Document(_) | Bson::Null | Bson::Undefined) =>
                {
                    return Err(crate::ddl_request::wrong_type(
                        "aggregate.readConcern",
                        value,
                        "object",
                    ));
                }
                Some("writeConcern")
                    if !matches!(value, Bson::Document(_) | Bson::Null | Bson::Undefined) =>
                {
                    return Err(crate::ddl_request::wrong_type(
                        "aggregate.writeConcern",
                        value,
                        "object",
                    ));
                }
                Some("collation") => collation = crate::collation::read_option(Some(value), false)?,
                _ => (),
            }
        }
        let values = values.ok_or_else(|| crate::ddl_request::missing("aggregate.pipeline"))?;
        // Nested IDL fields still get type and range checks, but the
        // explain envelope owns the actual execution deadline.
        let deadline = match outer {
            Some(request) => request.deadline,
            None => crate::read_metadata::deadline(command)?,
        };
        crate::session::validate(command)?;
        let operation_source = values.iter().any(|stage| {
            stage
                .as_document()
                .is_some_and(|stage| stage.contains_key("$currentOp"))
        });
        if crate::distinct::help_requested(command)? {
            return Ok(
                doc! {"help":"help for: aggregate Runs the aggregation command. See http://dochub.mongodb.org/core/aggregation for more details.","ok":1.0},
            );
        }
        if outer.is_some() && command.contains_key("explain") {
            return Err(Error::new(
                9,
                "FailedToParse",
                "The 'explain' option is illegal when a explain verbosity is also provided",
            ));
        }
        let inline = (command.get_bool("explain") == Ok(true)).then(|| crate::explain::Request {
            command: command.clone(),
            metadata: Document::new(),
            verbosity: crate::explain::Verbosity::QueryPlanner,
            nested: false,
            help: false,
            deadline,
        });
        let explain = outer.or(inline.as_ref());
        crate::query_settings::lookup(&self.engine.store, command, explain.is_some())?;
        let batch_size = match batch_size {
            Some(value) => value,
            None if command.contains_key("explain") => 101,
            None => return Err(Error::new(
                9,
                "FailedToParse",
                "The 'cursor' option is required, except for aggregate with the explain argument",
            )),
        };
        // Namespace errors take precedence over the preliminary stage parse,
        // even for sources that normally require a database aggregation.
        if explain.is_some() && command.contains_key("writeConcern") {
            return Err(Error::new(
                9,
                "FailedToParse",
                "Aggregation explain does not support the'writeConcern' option",
            ));
        }
        if let Some(name) = collection {
            crate::collection_stats::validate_namespace(database, name)?;
        } else if values.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "{aggregate: 1} is not valid for an empty pipeline.",
            ));
        }
        crate::pipeline_stage::validate_envelope(values)?;
        let writes_output = values.iter().any(|stage| {
            stage
                .as_document()
                .is_some_and(|s| s.contains_key("$out") || s.contains_key("$merge"))
        });
        if writes_output && operation_source {
            return Err(Error::unsupported(
                "output after $currentOp is not implemented",
            ));
        }
        if !operation_source && outer.is_none() {
            if let Some(stage) = crate::deployment_stage::concern(values) {
                crate::read_metadata::stage_concern(command, raw, stage)?;
            } else {
                crate::read_metadata::collection_concern(command, "aggregate", raw)?;
            }
            if writes_output {
                out::check_read_concern(command)?;
            }
            crate::write_concern::parse(command)?;
        }
        let _collation = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, database, collection)?
            .resolve(collation)?
            .for_pipeline()
            .enter();
        let mut operation_options = None;
        if operation_source {
            let raw_operands = match raw {
                Some(bytes) => crate::operation_source::raw_options(
                    bson::RawDocument::from_bytes(bytes)
                        .map_err(|error| Error::bad_value(error.to_string()))?,
                )?,
                None => Vec::new(),
            };
            let raw_operand = |index| {
                raw_operands
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map(|(_, raw)| *raw)
            };
            for (index, stage) in values.iter().enumerate() {
                if let Some(operand) = stage
                    .as_document()
                    .and_then(|stage| stage.get("$currentOp"))
                {
                    crate::operation_source::Options::preliminary(operand, raw_operand(index))?;
                }
            }
            if command.get_bool("apiStrict") == Ok(true) {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    "$currentOp is not allowed with 'apiStrict: true' in API Version 1",
                ));
            }
            for (index, stage) in values.iter().enumerate() {
                if let Some(operand) = stage
                    .as_document()
                    .and_then(|stage| stage.get("$currentOp"))
                {
                    operation_options = Some(crate::operation_source::Options::parse(
                        operand,
                        raw_operand(index),
                        database,
                        collection,
                    )?);
                }
            }
            if !values[0].as_document().unwrap().contains_key("$currentOp") {
                let first = values[0].as_document().unwrap().keys().next().unwrap();
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!(
                        "{{aggregate: 1}} is not valid for '{first}'; a collection is required."
                    ),
                ));
            }
            if values
                .iter()
                .skip(1)
                .any(|stage| stage.as_document().unwrap().contains_key("$currentOp"))
            {
                return Err(Error::new(
                    40602,
                    "Location40602",
                    "$currentOp is only valid as the first stage in a pipeline",
                ));
            }
            crate::write_concern::parse(command)?;
            crate::read_metadata::stage_concern(command, raw, "$currentOp")?;
        }
        crate::operation::set_deadline(deadline);
        crate::session_cache::check_interrupt()?;
        let context = self
            .engine
            .store
            .expression_context()
            .with_database(database)
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false))
            .bind_let(variables)?;
        if let (Some(name), Some(options)) = (
            collection,
            values
                .first()
                .and_then(Bson::as_document)
                .and_then(|stage| stage.get_document("$changeStream").ok()),
        ) {
            crate::deployment_stage::change_stream_api(options, context.api_strict())?;
            self.engine
                .store
                .read_transaction(&mut self.worker, |tx| tx.reject_view(database, name))?;
        }
        if crate::replica::active() {
            if let Some(position) = values.iter().position(|v| {
                v.as_document()
                    .is_some_and(|s| s.contains_key("$changeStream"))
            }) {
                if position != 0 {
                    return Err(crate::change_stream::misplaced());
                }
                let options = values[0]
                    .as_document()
                    .expect("validated stage")
                    .get_document("$changeStream")
                    .map_err(|_| Error::bad_value("Invalid $changeStream options"))?;
                crate::deployment_stage::change_stream_options(options, context.api_strict())?;
                let stages = crate::change_stream::stages(&values[1..], context.api_strict())?;
                let split = stages.len() + 1 < values.len();
                let pipeline = crate::aggregate::Pipeline::parse_external(stages, &context, false)?;
                if explain.is_some() {
                    return Err(Error::unsupported(
                        "Explaining a change stream is not implemented",
                    ));
                }
                let stream = self.engine.store.read_transaction(&mut self.worker, |tx| {
                    crate::change_stream::Stream::open(
                        tx, database, collection, options, pipeline, split,
                    )
                })?;
                let mut cursor = Cursor {
                    diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
                    database: database.into(),
                    collection: collection.unwrap_or("$cmd.aggregate").into(),
                    api: command::ApiParameters::from_validated(command),
                    collation: crate::collation::current(),
                    session: crate::session::Metadata::parse(command)?.id,
                    generation: None,
                    identifier: None,
                    source: CursorSource::Changes(Box::new(stream)),
                    remaining: None,
                    skip: 0,
                    remaining_time: None,
                    touched: Instant::now(),
                };
                let (batch, more) = self.page(&mut cursor, batch_size)?;
                return self.first_batch(cursor, batch, more);
            }
        }
        let (mut output, values) =
            out::Target::split(values, database, bypass_validation, &context)?;
        // An untargeted pipeline has no executor or deferred publication.
        // Still parse its stages and cursor options before returning.
        let empty_source = collection.is_some() && crate::router::unregistered(database);
        let empty_reply = || doc! {"cursor":{"id":0_i64,"ns":format!("{database}.{}",collection.unwrap_or_default()),"firstBatch":[]},"ok":1.0};
        if let Some(target) = output.as_ref().filter(|_| !empty_source) {
            if let Some((origin, worker)) = self.replicated.as_deref_mut() {
                target.validate(&origin.store, worker)?;
            } else {
                target.validate(&self.engine.store, &mut self.worker)?;
            }
        }
        let terminal = if let (Some(target), Some(request)) = (&output, explain) {
            let description = target.explain()?;
            // A live $out cannot run under execution explain. Drop the
            // writer and give the read pipeline just its terminal stage.
            if target.check_explain(request.verbosity).is_err() {
                output = None;
            }
            Some(description)
        } else {
            None
        };
        let allow_disk = command
            .get_bool("allowDiskUse")
            .unwrap_or_else(|_| self.engine.parameters.allow_disk());
        if let Some(options) = operation_options {
            let pipeline =
                crate::aggregate::Pipeline::parse_external(&values[1..], &context, allow_disk)?;
            if let Some(request) = explain {
                let mut source = if request.verbosity != crate::explain::Verbosity::QueryPlanner
                    && pipeline.needs_input()
                {
                    Some(crate::operation_source::Source::new(
                        options,
                        crate::operation::registry()?,
                        &self.engine,
                    ))
                } else {
                    None
                };
                return pipeline.explain_external(
                    request,
                    input::current_op(request),
                    || {
                        source
                            .as_mut()
                            .expect("requested operation snapshot")
                            .next()?
                            .map(crate::expression_value::Value::from_document)
                            .transpose()
                    },
                    None,
                    None,
                );
            }
            let mut cursor = Cursor {
                diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
                database: database.into(),
                collection: "$cmd.aggregate".into(),
                api: command::ApiParameters::from_validated(command),
                collation: crate::collation::current(),
                session: crate::session::Metadata::parse(command)?.id,
                generation: None,
                identifier: None,
                source: CursorSource::Operations {
                    pipeline: Box::new(pipeline),
                    source: crate::operation_source::Source::new(
                        options,
                        crate::operation::registry()?,
                        &self.engine,
                    ),
                },
                remaining: None,
                skip: 0,
                remaining_time: None,
                touched: Instant::now(),
            };
            let (batch, more) = self.page(&mut cursor, batch_size)?;
            return self.first_batch(cursor, batch, more);
        }
        let query_source =
            crate::query_source::source(values, collection.is_some(), &context, allow_disk)?;
        let (local, stages) =
            crate::session_listing::split(values, database, collection, context.api_strict())?;
        let values = stages.as_ref();
        let list_catalog = crate::storage::list_catalog::split(
            values,
            database,
            collection.is_some(),
            context.api_strict(),
        )?;
        let catalog = crate::storage::catalog_stage::Request::split(
            values,
            collection.is_some(),
            context.api_strict(),
        )?;
        let collection_stats =
            crate::collection_source::source(values, collection, &context, allow_disk)?;
        // Materialize a bounded-memory input stream for the existing pipeline.
        // Never hold a local storage transaction across a remote getMore.
        let mut distributed_generation = None;
        let distributed = if let Some(name) =
            collection.filter(|_| self.endpoint.routed() && !empty_source)
        {
            let predicate = values
                .first()
                .and_then(Bson::as_document)
                .and_then(|s| s.get_document("$match").ok())
                .unwrap_or(&empty);
            let rows = crate::router::peer::gather(
                &self.engine.store,
                &mut self.worker,
                (database, name),
                predicate,
                false,
                || {
                    if output.is_some() || hint.explicit() || explain.is_some() {
                        return Err(Error::unsupported(
                            "Distributed aggregation requires a read pipeline",
                        ));
                    }
                    Ok((
                        crate::aggregate::Pipeline::parse_external(values, &context, allow_disk)?,
                        crate::catalog::SnapshotWriter::new()?,
                    ))
                },
                |(_, writer), row, _| writer.push(&row),
            )?;
            if let Some(rows) = rows {
                distributed_generation = Some(rows.generation);
                let (pipeline, writer) = rows.output;
                Some((
                    name,
                    pipeline,
                    DocumentInput::Snapshot(Box::new(writer.finish()?)),
                ))
            } else {
                None
            }
        } else {
            None
        };
        let document_source = if distributed.is_some() {
            distributed
        } else if let Some(pipeline) = query_source {
            let stage = values[0].as_document().expect("validated query source");
            let input = if let Ok(options) = stage.get_document(crate::query_source::SETTINGS) {
                DocumentInput::QuerySettings(crate::query_settings::Listing::open(
                    &self.engine.store,
                    options,
                )?)
            } else if let Ok(options) = stage.get_document(crate::query_source::SAMPLED) {
                if self.engine.store.config_server() && !self.endpoint.routed() {
                    return Err(Error::unsupported(
                        "list sampled queries through the router",
                    ));
                }
                DocumentInput::SampledQueries(crate::query_source::sampled_namespace(options)?)
            } else {
                DocumentInput::Single(None)
            };
            Some(("$cmd.aggregate", pipeline, input))
        } else if let Some(users) = local {
            let pipeline =
                crate::aggregate::Pipeline::parse_external(values, &context, allow_disk)?;
            let source = DocumentInput::Sessions(users.open(&self.engine.sessions)?);
            Some(("$cmd.aggregate", pipeline, source))
        } else if list_catalog {
            let pipeline =
                crate::aggregate::Pipeline::parse_external(&values[1..], &context, allow_disk)?;
            if empty_source {
                return Ok(empty_reply());
            }
            let source = collection
                .map(|name| {
                    self.engine.store.read_transaction(&mut self.worker, |tx| {
                        crate::storage::list_catalog::Source::bind(tx, database, name)
                    })
                })
                .transpose()?;
            Some((
                collection.unwrap_or("$cmd.aggregate"),
                pipeline,
                DocumentInput::ListCatalog(source),
            ))
        } else if let Some(catalog) = catalog {
            let pipeline =
                crate::aggregate::Pipeline::parse_external(&values[1..], &context, allow_disk)?;
            Some((
                "$cmd.aggregate",
                pipeline,
                DocumentInput::ClusterCatalog(catalog),
            ))
        } else if let Some(tail) = crate::deployment_stage::distribution(
            values,
            database,
            collection.is_some(),
            context.api_strict(),
        )? {
            let pipeline = crate::aggregate::Pipeline::parse_external(tail, &context, allow_disk)?;
            Some((
                "$cmd.aggregate",
                pipeline,
                DocumentInput::ShardedDistribution,
            ))
        } else if let Some((kind, name, pipeline)) = collection_stats {
            if empty_source {
                return Ok(empty_reply());
            }
            let (source, prefix) =
                self.engine
                    .store
                    .read_transaction(&mut self.worker, |tx| match kind {
                        crate::collection_source::Kind::Index => {
                            tx.index_stats_source(database, name)
                        }
                        crate::collection_source::Kind::PlanCache => {
                            tx.resolve_view(database, name)
                        }
                    })?;
            if !prefix.is_empty() {
                return Err(kind.placement());
            }
            Some((name, pipeline, DocumentInput::CollectionStats(kind, source)))
        } else if values
            .iter()
            .any(|stage| stage.as_document().unwrap().contains_key("$collStats"))
        {
            let (stats, tail) = crate::collection_stats::Stage::parse(values)?;
            let collection = collection.ok_or_else(|| {
                Error::new(
                    73,
                    "InvalidNamespace",
                    "{aggregate: 1} is not valid for '$collStats'; a collection is required.",
                )
            })?;
            let pipeline = crate::aggregate::Pipeline::parse_external(tail, &context, allow_disk)?;
            if empty_source {
                return Err(Error::new(26, "NamespaceNotFound", format!("Unable to retrieve information for $collStats stage :: caused by :: database {database} not found")));
            }
            Some((collection, pipeline, DocumentInput::Statistics(stats)))
        } else if collection.is_none()
            && values
                .iter()
                .any(|stage| stage.as_document().unwrap().contains_key("$documents"))
        {
            let pipeline =
                crate::aggregate::Pipeline::parse_document_source(values, &context, allow_disk)?;
            let source =
                DocumentInput::Single(Some(crate::expression_value::Value::object(Vec::new())));
            Some(("$cmd.aggregate", pipeline, source))
        } else {
            None
        };
        if let Some((namespace, mut pipeline, mut input)) = document_source {
            if !crate::view::Definition::pipeline_references(values).is_empty() {
                self.engine.store.read_transaction(&mut self.worker, |tx| {
                    tx.check_view_references(database, values)
                })?;
            }
            pipeline.set_api_strict(context.api_strict());
            if let Some(request) = explain {
                let description = input.describe(request)?;
                let open = request.verbosity != crate::explain::Verbosity::QueryPlanner
                    && pipeline.needs_input();
                if open {
                    input.open_statistics(
                        &self.engine.store,
                        &mut self.worker,
                        database,
                        namespace,
                    )?;
                }
                return self.engine.store.read_transaction(&mut self.worker, |tx| {
                    if open {
                        input.open_catalog(tx, database)?;
                    }
                    pipeline.explain_external(
                        request,
                        description,
                        || input.next(),
                        Some((tx, database)),
                        terminal,
                    )
                });
            }
            let mut cursor = Cursor {
                diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
                database: database.into(),
                collection: namespace.into(),
                api: command::ApiParameters::from_validated(command),
                collation: crate::collation::current(),
                session: crate::session::Metadata::parse(command)?.id,
                generation: distributed_generation,
                identifier: None,
                source: CursorSource::Documents {
                    pipeline: Box::new(pipeline),
                    output,
                    input,
                },
                remaining: None,
                skip: 0,
                remaining_time: None,
                touched: Instant::now(),
            };
            let (batch, more) = self.page(&mut cursor, batch_size)?;
            return self.first_batch(cursor, batch, more);
        }
        if let Some(request) = explain.filter(|_| !empty_source) {
            let name = collection.ok_or_else(|| {
                let first = values
                    .first()
                    .and_then(Bson::as_document)
                    .and_then(|stage| stage.keys().next());
                Error::new(
                    73,
                    "InvalidNamespace",
                    match first {
                        Some(name) => format!(
                            "{{aggregate: 1}} is not valid for '{name}'; a collection is required."
                        ),
                        None => "{aggregate: 1} is not valid for an empty pipeline.".to_string(),
                    },
                )
            })?;
            return self.engine.store.read_transaction(&mut self.worker, |tx| {
                let (source, mut expanded) = tx.resolve_view(database, name)?;
                tx.check_view_references(database, values)?;
                let mut rewritten = None;
                let _physical = if source != name {
                    rewritten = Some(views::expanded_explain(
                        request, command, &source, &expanded,
                    )?);
                    Some(tx.source_ordering(database, &source)?.enter())
                } else {
                    None
                };
                expanded.extend_from_slice(values);
                let mut pipeline =
                    crate::aggregate::Pipeline::parse(&expanded, &context, allow_disk, &hint)?;
                pipeline.set_api_strict(context.api_strict());
                pipeline.explain(
                    tx,
                    (database, &source),
                    &hint,
                    rewritten.as_ref().unwrap_or(request),
                    terminal,
                )
            });
        }
        let mut expansion_error = None;
        let mut pipeline = if collection.is_none() {
            crate::aggregate::Pipeline::parse_external(values, &context, allow_disk)?
        } else {
            match crate::aggregate::Pipeline::parse(values, &context, allow_disk, &hint) {
                // A view can supply text scores, or move a metadata match
                // before the unpack stage that produces proximity results.
                Err(error) if matches!(error.code, 40218 | 40603) => {
                    expansion_error = Some(error);
                    crate::aggregate::Pipeline::parse(&[], &context, allow_disk, &Hint::None)?
                }
                result => result?,
            }
        };
        pipeline.set_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        if empty_source {
            if let Some(error) = expansion_error {
                return Err(error);
            }
            return Ok(empty_reply());
        }
        let collection = collection.ok_or_else(|| {
            Error::new(
                73,
                "InvalidNamespace",
                "collectionless aggregation requires a source stage",
            )
        })?;
        let mut cursor = Cursor {
            diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
            database: database.into(),
            collection: collection.into(),
            api: command::ApiParameters::from_validated(command),
            collation: crate::collation::current(),
            session: crate::session::Metadata::parse(command)?.id,
            generation: None,
            identifier: None,
            source: CursorSource::Aggregate {
                pipeline: Box::new(pipeline),
                collection: collection.into(),
                output,
            },
            remaining: None,
            skip: 0,
            remaining_time: None,
            touched: Instant::now(),
        };
        let (batch, more) = self
            .aggregate_page(&mut cursor, batch_size, true, |cursor, tx| {
                let (source, mut expanded) = tx.resolve_view(database, collection)?;
                tx.check_view_references(database, values)?;
                if source != collection {
                    cursor.collation = tx.source_ordering(database, &source)?;
                }
                let _physical = cursor.collation.enter();
                let CursorSource::Aggregate {
                    pipeline,
                    collection: physical,
                    ..
                } = &mut cursor.source
                else {
                    unreachable!()
                };
                if source != collection || !expanded.is_empty() {
                    expanded.extend_from_slice(values);
                    **pipeline =
                        crate::aggregate::Pipeline::parse(&expanded, &context, allow_disk, &hint)?;
                    pipeline.set_api_strict(command.get_bool("apiStrict").unwrap_or(false));
                } else if let Some(error) = expansion_error {
                    return Err(error);
                }
                *physical = source;
                let identity = tx.collection_scan_identity(database, physical)?;
                cursor.generation = identity.map(|(generation, _)| generation);
                pipeline
                    .resolve_hint(tx, database, physical, &hint, cursor.generation.is_some())
                    .map_err(|error| {
                        error.with_plan_context(|attempted| {
                            pipeline.hint_diagnostic(Some(tx), attempted, database, physical)
                        })
                    })?;
                if let Some((_, id)) = identity {
                    pipeline.record_scan(tx, database, id);
                }
                Ok(())
            })
            .map_err(|error| {
                error.with_plan_context(|attempted| {
                    let CursorSource::Aggregate {
                        pipeline,
                        collection: physical,
                        ..
                    } = &mut cursor.source
                    else {
                        unreachable!()
                    };
                    pipeline.hint_diagnostic(None, attempted, database, physical)
                })
            })?;
        self.first_batch(cursor, batch, more)
    }

    fn find(
        &mut self,
        command: &Document,
        raw: Option<&[u8]>,
        explain: Option<&crate::explain::Request>,
    ) -> Result<Document> {
        let allowed = &[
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
            "maxTimeMS",
            "readConcern",
            "help",
        ];
        let mut unsupported = None;
        let tailable = command.get_bool("tailable") == Ok(true);
        let return_key = command.get_bool("returnKey") == Ok(true);
        for (key, _) in command {
            if views::is_find_field(key) || (key == "writeConcern" && explain.is_some()) {
                continue;
            } else if key == "writeConcern" {
                unsupported.get_or_insert_with(|| {
                    Error::new(
                        40415,
                        "IDLUnknownField",
                        format!("unsupported field '{key}'"),
                    )
                });
            } else {
                crate::ddl_request::field("FindCommandRequest", key, allowed)?;
            }
        }
        command::validate_database_field(command)?;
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
        let mut allow_disk = self.engine.parameters.allow_disk();
        let no_table_scan = self.engine.parameters.limits.no_table_scan();
        let mut single_batch = false;
        let mut hint = Hint::None;
        for (field, value) in command {
            views::find_field(command, field, value)?;
            match field.as_str() {
                Some("maxTimeMS") => crate::read_deadline::idl("find", value)?,
                Some("filter") => {
                    filter = value.as_document().ok_or_else(|| {
                        Error::new(
                            14,
                            "TypeMismatch",
                            "Expected field filterto be of type object",
                        )
                    })?
                }
                Some("projection") => {
                    projection_spec = value
                        .as_document()
                        .ok_or_else(|| type_error(field, "object"))?
                }
                Some("sort") => {
                    sort_spec = Some(
                        value
                            .as_document()
                            .ok_or_else(|| type_error(field, "object"))?,
                    )
                }
                Some("let") => {
                    variables = match value {
                        Bson::Document(spec) => spec,
                        Bson::Null | Bson::Undefined => &empty,
                        _ => return Err(type_error(field, "object")),
                    };
                }
                Some("collation") => collation = crate::collation::read_option(Some(value), true)?,
                Some("limit") => limit = find_count(command, field, 0)?,
                Some("skip") => skip = find_count(command, field, 0)?,
                Some("batchSize") => {
                    if !matches!(value, Bson::Null | Bson::Undefined)
                        && crate::key::numeric_i64(value)?.is_none()
                    {
                        return Err(crate::ddl_request::wrong_types(
                            "FindCommandRequest.batchSize",
                            value,
                            "double, long, decimal, int",
                        ));
                    }
                    batch_size = find_count(command, field, 101)?;
                }
                Some("allowDiskUse") => allow_disk = boolean(command, field, allow_disk)?,
                Some("singleBatch") => single_batch = boolean(command, field, false)?,
                Some("hint") => hint = Hint::parse(Some(value))?,
                _ => (),
            }
        }
        let deadline = match explain {
            Some(request) => request.deadline,
            None => crate::read_metadata::deadline(command)?,
        };
        crate::session::validate(command)?;
        crate::request_metadata::comment_size(command)?;
        if explain.is_none() && crate::distinct::help_requested(command)? {
            return Ok(doc! {"help":"help for: find query for documents","ok":1.0});
        }
        if explain.is_none() {
            crate::read_metadata::collection_concern(command, "find", raw)?;
        }
        if let Some(error) = unsupported {
            return Err(error);
        }
        let _collation = self
            .engine
            .store
            .namespace_ordering(&mut self.worker, database, Some(collection))?
            .resolve(collation)?
            .enter();
        crate::operation::set_deadline(deadline);
        crate::session_cache::check_interrupt()?;
        views::validate_find_options(command)?;
        let settings =
            crate::query_settings::lookup(&self.engine.store, command, explain.is_some())?;
        if settings.as_ref().is_some_and(|s| s.filter.is_some()) {
            hint = Hint::None;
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
        let sort = sort_spec.map(Sort::parse_find).transpose()?.flatten();
        let natural_sort = sort.as_ref().and_then(|sort| sort.natural_reverse);
        let natural_hint = hint.natural_direction()?;
        if natural_sort.is_some() && hint.index() {
            return Err(Error::bad_value(
                "index hint not allowed with $natural sort order",
            ));
        }
        if natural_sort
            .zip(natural_hint)
            .is_some_and(|(sort, hint)| sort != hint)
        {
            return Err(Error::bad_value(
                "$natural hint must be in the same direction as $natural sort order",
            ));
        }
        let disable_point = natural_sort.is_some() || hint.explicit() || tailable;
        let sort = sort.filter(|sort| sort.natural_reverse.is_none());
        let mut query = Query::parse_unoptimized(filter, &context)?;
        let proximity = query.near().is_some();
        let text = query.text().is_some();
        if text {
            // Text index availability is checked before metadata projection
            // and before a view can rewrite the find into a pipeline.
            self.engine.store.read_transaction(&mut self.worker, |tx| {
                tx.text_entry(database, collection).map(|_| ())
            })?;
            if tailable {
                return Err(Error::bad_value(
                    "text and tailable cursor not allowed in same query",
                ));
            }
        }
        if tailable && proximity {
            return Err(Error::bad_value(
                "Tailable cursors and geo $near cannot be used together",
            ));
        }
        if let Some(sort) = &sort {
            sort.validate_distance(proximity)?;
            if command.get_bool("apiStrict") == Ok(true) && sort.has_text_score() {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    "Provided apiStrict is true with an unstable meta field \"textScore\"",
                ));
            }
            sort.validate_text_score(text)?;
        }
        if proximity && natural_sort.is_some() {
            return Err(Error::bad_value(
                "geoNear expression not allowed with $natural sort order",
            ));
        }
        if proximity && natural_hint.is_some() {
            return Err(Error::bad_value(
                "geoNear expression not allowed with $natural hint",
            ));
        }
        // Empty membership selects EOF before sort validation. Folding a
        // constant $expr has different plan behavior, so inspect the original
        // predicate tree before optimization removes or creates this shape.
        let plan_eof = query.trivially_false();
        let context = context.with_proximity(proximity).with_text_score(text);
        let mut expanded;
        if command.get_bool("showRecordId") == Ok(true)
            && !projection_spec.contains_key("$recordId")
        {
            expanded = projection_spec.clone();
            expanded.insert("$recordId", bson::doc! {"$meta":"recordId"});
            projection_spec = &expanded;
        }
        let mut projection = Projection::parse_unoptimized(projection_spec, &context)?;
        projection.prepare_metadata(sort.as_ref())?;
        if projection.needs_position() && query.uses_expression() {
            return Err(Error::new(
                224,
                "QueryFeatureNotAllowed",
                "$expr is not allowed with positional projection",
            ));
        }
        query.optimize()?;
        if explain.is_some() && sort.is_none() && !disable_point && skip == 0 {
            query.normalize_explain_point();
        }
        query.clear_expression_caches();
        projection.optimize()?;
        if projection.needs_position() {
            query.normalize();
        }
        if !text
            && self.engine.store.read_transaction(&mut self.worker, |tx| {
                let Some(view) = tx.view_definition(database, collection)? else {
                    return Ok(false);
                };
                if !tx.is_timeseries_view(database, &view)? {
                    view.check_ordering(None)?;
                }
                Ok(true)
            })?
        {
            return self.find_view(command, explain);
        }
        // Text queries validate min/max in the text planner. A tailable
        // cursor scans the capped store in record order, so after the find
        // field type checks there is no index range to construct.
        let range = if text || tailable {
            None
        } else {
            crate::hint::FindRange::parse(command)?
        };
        if range.is_some() && proximity {
            return Err(Error::unsupported(
                "find bounds require an ordinary index scan",
            ));
        }
        if crate::router::active() {
            let remaining = (limit > 0).then_some(limit);
            if let Some(rows) = crate::router::peer::gather(
                &self.engine.store,
                &mut self.worker,
                (database, collection),
                filter,
                command.get_bool("allowPartialResults") == Ok(true),
                || {
                    if text
                        || proximity
                        || tailable
                        || hint.explicit()
                        || range.is_some()
                        || explain.is_some()
                        || natural_sort.is_some()
                        || return_key
                        || command.get_bool("showRecordId") == Ok(true)
                    {
                        return Err(Error::unsupported(
                            "Distributed find requires an ordinary document query",
                        ));
                    }
                    let sort = match &sort {
                        Some(sort) => sort.clone(),
                        None => Sort::parse(&doc! {"_id":1})?
                            .ok_or_else(|| Error::bad_value("Invalid sort"))?,
                    };
                    Ok(Sorter::new(
                        sort,
                        allow_disk,
                        remaining.and_then(|n| n.checked_add(skip)),
                    ))
                },
                |sorter, row, _| {
                    if query.matches(&row)? {
                        sorter.push(row, &projection)?;
                    }
                    Ok(())
                },
            )? {
                // Apply skip, limit and projection once on the merged order.
                let mut cursor = Cursor {
                    diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
                    database: database.into(),
                    collection: collection.into(),
                    api: command::ApiParameters::from_validated(command),
                    collation: crate::collation::current(),
                    session: crate::session::Metadata::parse(command)?.id,
                    generation: Some(rows.generation),
                    identifier: None,
                    source: CursorSource::Sorted {
                        rows: rows.output.finish()?,
                        projection: Box::new(projection),
                        query,
                        filter: false,
                        defer_limit_eof: false,
                        partial: rows.partial,
                    },
                    remaining,
                    skip,
                    remaining_time: None,
                    touched: Instant::now(),
                };
                let (batch, more) = self.page(&mut cursor, batch_size)?;
                return self.first_batch(cursor, batch, more && !single_batch);
            }
        }
        let (cursor, explanation, batch, more) =
            self.engine.store.read_transaction(&mut self.worker, |tx| {
                projection.bind_record_id(tx, database, collection, return_key)?;
                let policy = if let Some(filter) = settings.as_ref().and_then(|s| s.filter.clone())
                {
                    crate::plan_cache::filters::Policy::from_settings(filter)?
                } else {
                    tx.index_filter(
                        database,
                        collection,
                        &query,
                        sort.as_ref(),
                        || projection.cache_fields(),
                        &hint,
                    )?
                };
                // Tailable cursors always scan the capped record store, even
                // when a hint names an existing (or an absent) index.
                let hint = if tailable {
                    &Hint::None
                } else {
                    policy.hint(&hint)
                };
                let direction = if tailable {
                    Some(natural_hint.unwrap_or(false))
                } else {
                    natural_sort.or(hint.natural_direction()?)
                };
                if range.is_some() && (!hint.index() || policy.active()) {
                    return Err(Error::bad_value(
                        "find min and max require an effective index hint",
                    ));
                }
                let reverse = direction.unwrap_or(false);
                let disable_point = disable_point || !policy.identifier();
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
                let geographic = if !text
                    && !proximity
                    && !hint.explicit()
                    && direction.is_none()
                    && !plan_eof
                {
                    tx.geographic_read_index(
                        database,
                        collection,
                        &query,
                        command.get_bool("apiStrict").unwrap_or(false),
                        &policy,
                    )?
                } else {
                    None
                };
                let competition = if !text
                    && !proximity
                    && !hint.explicit()
                    && !plan_eof
                    && direction.is_none()
                    && geographic.is_none()
                    && explain.is_none()
                {
                    sort.as_ref()
                        .map(|sort| {
                            crate::secondary_scan::Competition::plan(
                                tx,
                                database,
                                collection,
                                &query,
                                sort,
                                &policy,
                                command.get_bool("apiStrict") == Ok(true),
                            )
                        })
                        .transpose()?
                        .flatten()
                } else {
                    None
                };
                let bounded_sort = if competition.is_none()
                    && !text
                    && !proximity
                    && !hint.explicit()
                    && !plan_eof
                    && direction.is_none()
                    && geographic.is_none()
                    && sort.as_ref().is_some_and(Sort::sorts_identifier)
                    && (return_key
                        || projection.needs_index_key()
                        || tx.has_wildcard_index(database, collection)?)
                {
                    tx.automatic_read_index(
                        database,
                        collection,
                        &query,
                        command.get_bool("apiStrict").unwrap_or(false),
                        &policy,
                    )?
                    .filter(|index| {
                        return_key || projection.needs_index_key() || index.wildcard.is_some()
                    })
                } else {
                    None
                };
                let secondary = text
                    || proximity
                    || hint.secondary()
                    || competition.is_some()
                    || geographic.is_some()
                    || bounded_sort.is_some();
                let primary = !secondary && policy.identifier() && direction.is_none();
                let mut original = None;
                if !secondary && explain.is_none() {
                    if let Some(bound) = tx.clustered_predicate(database, collection, &query)? {
                        // Matcher changes for record boundaries must never be
                        // exposed in a hint or tailable diagnostic.
                        original = Some(Box::new(std::mem::replace(&mut query, bound)));
                    }
                }
                let natural_clustered_sort = !secondary
                    && policy.forward_clustered_sort
                    && direction.is_some_and(|rev| rev != sort.as_ref().unwrap().fields[0].1);
                let index_sort = primary
                    && (crate::collation::matches_identifier() || policy.forward_clustered_sort)
                    && sort.as_ref().is_some_and(Sort::sorts_identifier);
                let trial =
                    if primary && range.is_none() && !plan_eof && (sort.is_none() || index_sort) {
                        query.identifier_trials()?
                    } else {
                        None
                    };
                let trial_reverse = index_sort.then(|| !sort.as_ref().unwrap().fields[0].1);
                let branches = if primary && range.is_none() {
                    query.identifier_branches()?.map(|branches| {
                        let order = if index_sort {
                            crate::index_branches::Order::Sorted(
                                !sort.as_ref().unwrap().fields[0].1,
                            )
                        } else {
                            crate::index_branches::Order::Sequential
                        };
                        crate::index_branches::Cursor::new(branches, order)
                    })
                } else {
                    None
                };
                let bounds = if primary {
                    match &range {
                        Some(range) => Some(Arc::new(range.for_index(&doc! {"_id": 1})?)),
                        None => query.identifier_bounds()?.map(Arc::new),
                    }
                } else {
                    None
                };
                let order = if index_sort {
                    ScanOrder::Identifier(
                        !policy.forward_clustered_sort
                            && !sort.as_ref().unwrap().fields[0].1
                            && !(explain.is_some()
                                && bounds.as_ref().is_some_and(|bounds| bounds.is_point())),
                    )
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
                if !secondary
                    && (order.identifier() || branches.is_some() || trial.is_some())
                    && (!literal_point
                        || return_key
                        || command.get_bool("showRecordId") == Ok(true))
                {
                    projection.identifier_key(
                        literal_point && command.get_bool("showRecordId") != Ok(true),
                    );
                }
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
                let sort = sort.filter(|_| !index_sort && !natural_clustered_sort);
                // An explained sorted/skipped point uses the identifier scan that its
                // FETCH/IXSCAN plan describes. It must consume a row before skipping.
                let disable_point = disable_point || explain.is_some() && (skip != 0 || index_sort);
                let cache_key = if explain.is_none() && trial.is_some() && !hint.explicit() {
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
                    diagnostic: crate::cursor_diagnostic::Diagnostic::new(command),
                    database: database.into(),
                    collection: collection.into(),
                    api: command::ApiParameters::from_validated(command),
                    collation: crate::collation::current(),
                    session: crate::session::Metadata::parse(command)?.id,
                    generation: None,
                    identifier: None,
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
                                {
                                    if return_key {
                                        projection.only_keys();
                                    }
                                    projection
                                },
                                skip,
                                limit,
                            )
                            .with_cache(cache_key),
                        ))
                    } else {
                        CursorSource::Data {
                            tail: None,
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
                    remaining_time: None,
                    touched: Instant::now(),
                };
                let mut explanation = None;
                let (batch, more) = (|| {
                    let identity = tx.collection_scan_identity(database, collection)?;
                    cursor.generation = identity.map(|(generation, _)| generation);
                    if tailable && identity.is_some() {
                        let Some(info) = tx.tail_info(database, collection)? else {
                            let message = crate::query::PlanContext {
                                batch_size: command
                                    .get("batchSize")
                                    .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
                                    .map(|_| batch_size),
                                limit: (limit != 0).then_some(limit as u64),
                                skip: skip as u64,
                                projection: Some(crate::query::ProjectionSpec::Bson(
                                    projection_spec,
                                )),
                                collation: collation.filter(|spec| !spec.is_empty()),
                                ..crate::query::PlanContext::new(
                                    database,
                                    collection,
                                    original
                                        .as_deref()
                                        .unwrap_or_else(|| cursor.diagnostic_query()),
                                )
                            }
                            .with_message(b"tailable cursor requested on non capped collection")?;
                            return Err(Error::from_bytes(2, "BadValue", message));
                        };
                        let CursorSource::Data { tail, .. } = &mut cursor.source else {
                            unreachable!()
                        };
                        *tail = Some(Box::new(tailable::State::new(info, command)?));
                    }
                    // Score all eligible candidates before automatic selection
                    // replaces a data cursor with a single secondary scan.
                    if let Some(request) = explain.filter(|_| {
                        identity.is_some()
                            && !hint.explicit()
                            && direction.is_none()
                            && !policy.active()
                            && serialization_error.is_none()
                    }) {
                        if let Some(scan) = cursor.find_scan(request, false) {
                            if let Some(reply) = scan.explain_competition(
                                tx,
                                (database, collection),
                                request,
                                &policy,
                                command.get_bool("apiStrict") == Ok(true),
                            )? {
                                explanation = Some(reply);
                                return Ok((Vec::new(), false));
                            }
                        }
                    }
                    // Identifier ordering is already encoded in the data scan.
                    // Its removed sort must not look like an unsorted request.
                    if !hint.explicit() && direction.is_none() && !plan_eof && !index_sort {
                        if let CursorSource::Data {
                            query,
                            projection,
                            sort,
                            allow_disk,
                            bounds: None,
                            ..
                        } = &cursor.source
                        {
                            let api_strict = command.get_bool("apiStrict").unwrap_or(false);
                            let mut indexes = match sort {
                                Some(sort) => tx
                                    .automatic_sort_index(
                                        database, collection, query, sort, api_strict, &policy,
                                    )?
                                    .into_iter()
                                    .collect(),
                                None => tx.bounded_read_indexes(
                                    database,
                                    collection,
                                    query,
                                    api_strict,
                                    &policy,
                                    usize::MAX,
                                )?,
                            };
                            let compete = explain.is_none()
                                && !return_key
                                && !projection.needs_index_key()
                                && crate::secondary_scan::Competition::supports_unsorted(
                                    query, &indexes,
                                );
                            if indexes.len() == 1 || compete {
                                let mut source = crate::secondary_scan::Cursor::new(
                                    query.clone(),
                                    (**projection).clone(),
                                    sort.as_deref().cloned(),
                                    *allow_disk,
                                    false,
                                );
                                if return_key {
                                    source.return_keys();
                                }
                                if compete {
                                    source.resolve_unsorted(
                                        tx,
                                        (database, collection),
                                        indexes,
                                        api_strict,
                                        skip,
                                        cursor.remaining,
                                    )?;
                                } else {
                                    source.resolve_automatic_index(
                                        indexes.pop().unwrap(),
                                        api_strict,
                                    )?;
                                }
                                cursor.source = CursorSource::Secondary(Box::new(source));
                            }
                        }
                    }
                    if let CursorSource::Secondary(source) = &mut cursor.source {
                        if return_key && !text {
                            source.return_keys();
                        }
                        if text {
                            source.resolve_text(
                                tx,
                                database,
                                collection,
                                &policy,
                                crate::text_search::Options {
                                    strict: command.get_bool("apiStrict") == Ok(true),
                                    hinted: hint.explicit(),
                                    natural_sort: natural_sort.is_some(),
                                    min_max: ["min", "max"].iter().any(|name| {
                                        command.get_document(name).is_ok_and(|d| !d.is_empty())
                                    }),
                                },
                                command.get_bool("returnKey") == Ok(true),
                            )?;
                        } else if proximity {
                            if let Some(index) = tx.proximity_index(
                                database,
                                collection,
                                source.diagnostic_query(),
                                hint,
                                command.get_bool("apiStrict").unwrap_or(false),
                                &policy,
                            )? {
                                source.resolve_proximity(index)?;
                            }
                        } else if let Some(index) = geographic {
                            source.resolve_geographic(index)?;
                        } else if let Some(plans) = competition {
                            source.resolve_competition(
                                tx,
                                (database, collection),
                                plans,
                                skip,
                                cursor.remaining,
                            )?;
                        } else if let Some(index) = bounded_sort {
                            source.resolve_index(index)?;
                        } else if secondary {
                            source.resolve(
                                tx,
                                database,
                                collection,
                                hint,
                                command.get_bool("apiStrict").unwrap_or(false),
                                range.as_ref(),
                            )?;
                        }
                    } else {
                        if return_key && !tailable {
                            if let CursorSource::Data { projection, .. } = &mut cursor.source {
                                projection.only_keys();
                            }
                        }
                        hint.validate_collection(cursor.generation.is_some())?;
                    }
                    if cursor.generation.is_some() {
                        if let Some(error) = &serialization_error {
                            return Err(error.clone());
                        }
                        // Apply the policy to the chosen path, after automatic
                        // indexes have had a chance to replace a natural scan.
                        if no_table_scan
                            && !filter.is_empty()
                            && !literal_point
                            && matches!(
                                cursor.source,
                                CursorSource::Data {
                                    order: ScanOrder::Natural(_),
                                    branches: None,
                                    plan_eof: false,
                                    ..
                                }
                            )
                            && tx.tail_info(database, collection)?.is_none()
                        {
                            return Err(Error::new(
                                291,
                                "NoQueryExecutionPlans",
                                "No indexed plan available with notablescan enabled",
                            )
                            .planning());
                        }
                    }
                    if let Some(request) = explain {
                        let mut response = cursor.explain(tx, request, policy.active())?;
                        if let Ok(planner) = response.get_document_mut("queryPlanner") {
                            planner.insert("indexFilterSet", policy.active());
                        }
                        explanation = Some(response);
                        Ok((Vec::new(), false))
                    } else {
                        // A cursor counts once when the plan opens, including
                        // batchSize zero, and only for its selected access path.
                        if let Some((_, identifier)) = identity {
                            let index = match &cursor.source {
                                CursorSource::Secondary(source) => source.index_for_stats(),
                                CursorSource::Trial(_) => Some(identifier),
                                CursorSource::Data {
                                    order,
                                    branches,
                                    plan_eof: false,
                                    ..
                                } if matches!(order, ScanOrder::Identifier(_))
                                    || branches.is_some()
                                    || literal_point =>
                                {
                                    Some(identifier)
                                }
                                _ => None,
                            };
                            if let Some(id) = index {
                                if id == identifier {
                                    cursor.identifier = Some(id);
                                }
                                tx.index_access(database, id);
                            } else if matches!(
                                cursor.source,
                                CursorSource::Data {
                                    plan_eof: false,
                                    ..
                                }
                            ) {
                                tx.scanned_collection(database, identifier, tailable);
                            }
                        }
                        cursor.data_page(tx, batch_size, true)
                    }
                })()
                .map_err(|error| {
                    error.with_plan_context(|attempted| {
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
                                original
                                    .as_deref()
                                    .unwrap_or_else(|| cursor.diagnostic_query()),
                            )
                        }
                        .format_indexed(tx, attempted)
                    })
                })?;
                Ok((cursor, explanation, batch, more))
            })?;
        if let Some(mut explanation) = explanation {
            if let Some(setting) = settings {
                setting.annotate(&mut explanation);
            }
            return Ok(explanation);
        }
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
        let token = cursor.resume_token();
        let partial = cursor.partial_results();
        let header_first = matches!(cursor.source, CursorSource::Catalog { .. })
            || (cursor.diagnostic.routed_aggregate() && token.is_none());
        let id = self.register_cursor(cursor, batch.len(), more)?;
        if header_first {
            return Ok(
                doc! {"cursor":{"id":id, "ns":format!("{database}.{collection}"), "firstBatch":batch}, "ok":1.0},
            );
        }
        Ok(cursor_response(
            &database,
            &collection,
            id,
            "firstBatch",
            batch,
            token,
            partial,
        ))
    }

    fn register_cursor(&mut self, mut cursor: Cursor, returned: usize, more: bool) -> Result<i64> {
        cursor.diagnostic.transaction = self.worker.transaction_number();
        if cursor.diagnostic.transaction.is_none() {
            cursor.diagnostic.point = self.worker.point();
        }
        cursor.diagnostic.returned(returned);
        if more {
            let mut cursors = self
                .engine
                .cursors
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
            cursors.expire();
            // Sort executors enforce their own memory budgets. An aggregate
            // registry cap would reject valid cursors based on unrelated work.
            let id = loop {
                let bytes = bson::Uuid::new().bytes();
                let candidate = i64::from_le_bytes(bytes[..8].try_into().unwrap()) & i64::MAX;
                if candidate != 0
                    && !cursors.active.contains_key(&candidate)
                    && !cursors.pinned.contains_key(&candidate)
                {
                    break candidate;
                }
            };
            crate::session_cache::check_interrupt()?;
            if cursor.tail().is_none() && !cursor.awaits_data() {
                cursor.remaining_time = crate::operation::remaining_time();
            }
            cursors.opened += 1;
            cursors.active.insert(id, cursor);
            Ok(id)
        } else {
            Ok(0)
        }
    }

    fn page(&mut self, cursor: &mut Cursor, batch_size: usize) -> Result<(Vec<Document>, bool)> {
        let _collation = cursor.collation.enter();
        cursor.touched = Instant::now();
        if !cursor.diagnostic.is_new() {
            crate::operation::set_deadline(
                cursor
                    .remaining_time
                    .and_then(|remaining| Instant::now().checked_add(remaining)),
            );
            // Idle time between requests does not consume the cursor's budget.
            // Expiration before entering the executor has no executor context.
            crate::session_cache::check_interrupt()?;
        }
        // Open a statistics snapshot only on demand. In particular a batch
        // size of zero permits catalog changes before the first getMore.
        if let CursorSource::Documents {
            pipeline, input, ..
        } = &mut cursor.source
        {
            if batch_size > 0 && pipeline.needs_input() {
                input
                    .open_statistics(
                        &self.engine.store,
                        &mut self.worker,
                        &cursor.database,
                        &cursor.collection,
                    )
                    .map_err(|error| {
                        // Even view validation happens inside the running stage.
                        error.with_context(if cursor.diagnostic.is_new() {
                            "PlanExecutor error during aggregation"
                        } else {
                            "Executor error during getMore"
                        })
                    })?;
            }
        }
        if let CursorSource::Changes(stream) = &mut cursor.source {
            let first = cursor.diagnostic.is_new();
            return self
                .engine
                .store
                .read_transaction(&mut self.worker, |tx| stream.page(tx, batch_size, first))
                .map_err(|error| {
                    error.with_executor_context(if first {
                        "PlanExecutor error during aggregation"
                    } else {
                        "Executor error during getMore"
                    })
                });
        }
        if let CursorSource::Operations { pipeline, source } = &mut cursor.source {
            return pipeline
                .page_external(batch_size, || source.next())
                .map_err(|error| {
                    error.with_executor_context(if cursor.diagnostic.is_new() {
                        "PlanExecutor error during aggregation"
                    } else {
                        "Executor error during getMore"
                    })
                });
        }
        if let CursorSource::Catalog { snapshot } = &mut cursor.source {
            let (mut rows, more) = snapshot.page(batch_size)?;
            if !cursor.diagnostic.is_new() && crate::timeseries::is_bucket(&cursor.collection) {
                for row in &mut rows {
                    if let Ok(spec) = row.get_document_mut("spec") {
                        crate::timeseries::index::physical_reply(spec);
                    } else {
                        crate::timeseries::index::physical_reply(row);
                    }
                }
            }
            return Ok((rows, more));
        }
        if cursor.output_target().is_some() {
            let first = cursor.diagnostic.is_new();
            return self.aggregate_page(cursor, batch_size, first, |_, _| Ok(()));
        }
        self.engine.store.read_transaction(&mut self.worker, |tx| {
            cursor.data_page(tx, batch_size, false)
        })
    }

    // Only called for a successful, authorized getMore when the server has
    // promised the next batch on this connection and the stream breaks.
    pub(crate) fn discard_exhaust(&mut self, id: i64) {
        if let Ok(mut cursors) = self.engine.cursors.lock() {
            cursors.active.remove(&id);
        }
    }

    fn get_more(&mut self, command: &Document, raw: Option<&[u8]>) -> Result<Document> {
        crate::ddl_request::read_fields(
            command,
            "getMore",
            &[
                "getMore",
                "collection",
                "batchSize",
                "maxTimeMS",
                "readConcern",
                "writeConcern",
                "help",
            ],
        )?;
        if let Some(value) = command.get("maxTimeMS") {
            crate::read_deadline::idl("getMore", value)?;
        }
        // getMore's own maxTimeMS is an awaitData wait limit. Ordinary cursors
        // inherit the processing budget from their originating read command.
        let mut wait_until = crate::read_metadata::deadline(command)?;
        if wait_until.is_none() && command.contains_key("maxTimeMS") {
            wait_until = Some(Instant::now());
        }
        let database = string(command, "$db")?;
        let collection = string(command, "collection")?;
        let batch_size = match command.get("batchSize") {
            None | Some(Bson::Null | Bson::Undefined) => usize::MAX,
            Some(value) => match crate::key::numeric_i64(value)?.ok_or_else(|| {
                crate::ddl_request::wrong_types(
                    "getMore.batchSize",
                    value,
                    "int, double, decimal, long",
                )
            })? {
                0 => usize::MAX,
                n if n < 0 => {
                    return Err(Error::bad_value(format!(
                        "BSON field 'batchSize' value must be >= 0, actual value '{n}'"
                    )))
                }
                count => count as usize,
            },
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
        if crate::distinct::help_requested(command)? {
            return Ok(
                doc! {"help":"help for: getMore retrieve more results from an existing cursor","ok":1.0},
            );
        }
        crate::read_metadata::collection_concern(command, "getMore", raw)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        let engine = Arc::clone(&self.engine);
        let mut cursors = engine
            .cursors
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "cursor registry is poisoned"))?;
        cursors.expire();
        if cursors
            .pinned
            .get(&id)
            .is_some_and(|p| p.routed == self.endpoint.routed())
        {
            return Err(Error::new(
                143,
                "CursorInUse",
                format!("cursor id {id} is already in use"),
            ));
        }
        let cursor = cursors
            .active
            .get_mut(&id)
            .filter(|c| c.diagnostic.routed == self.endpoint.routed())
            .ok_or_else(|| Error::new(43, "CursorNotFound", format!("cursor id {id} not found")))?;
        cursor.diagnostic.authorize()?;
        crate::session::Id::validate_continuation(
            cursor.session.as_ref(),
            crate::session::Metadata::parse(command)?.id.as_ref(),
            id,
        )?;
        transaction::check_cursor(
            id,
            cursor.diagnostic.transaction,
            self.worker.transaction_number(),
        )?;
        if cursor.database != database || cursor.collection != collection {
            return Err(Error::new(
                13,
                "Unauthorized",
                "getMore namespace does not match the cursor namespace",
            ));
        }
        if command.contains_key("maxTimeMS") && !cursor.awaits_data() {
            return Err(Error::bad_value(
                "cannot set maxTimeMS on getMore command for a non-awaitData cursor",
            ));
        }
        // A rejected continuation must neither advance nor destroy the cursor.
        cursor.api.validate_continuation(command)?;
        let interrupted = crate::session_cache::current_token()?;
        let cursor = cursors.active.remove(&id).expect("validated cursor");
        cursors.pinned.insert(
            id,
            Pinned {
                routed: cursor.diagnostic.routed,
                metadata_check: cursor.diagnostic.metadata_check(),
                no_timeout: cursor.diagnostic.no_timeout(),
                owner: cursor.diagnostic.owner.clone(),
                database: cursor.database.clone(),
                collection: cursor.collection.clone(),
                session: cursor.session.clone(),
                interrupted,
            },
        );
        let mut pin = CursorPin {
            engine: Arc::clone(&engine),
            id,
            cursor: Some(cursor),
        };
        drop(cursors);
        let checked_out = pin.cursor.as_ref().expect("pinned cursor");
        crate::operation::attach_cursor(id, &checked_out.diagnostic)?;
        if let Some(points) = &engine.test_commands {
            points
                .at(self.endpoint)
                .after_checkout(matches!(checked_out.source, CursorSource::Changes(_)))?;
        }
        let (batch, more) = self.continue_cursor(
            pin.cursor.as_mut().expect("pinned cursor"),
            batch_size,
            wait_until,
        )?;
        pin.cursor
            .as_mut()
            .expect("pinned cursor")
            .diagnostic
            .returned(batch.len());
        pin.cursor.as_mut().expect("pinned cursor").remaining_time =
            crate::operation::remaining_time();
        let cursor = pin.cursor.as_ref().expect("pinned cursor");
        let token = cursor.resume_token();
        let partial = cursor.partial_results();
        pin.finish(more)?;
        Ok(cursor_response(
            database,
            collection,
            if more { id } else { 0 },
            "nextBatch",
            batch,
            token,
            partial,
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
        for id in &ids {
            let owner = cursors
                .active
                .get(id)
                .filter(|c| c.diagnostic.routed == self.endpoint.routed())
                .map(|c| c.diagnostic.owner.as_ref())
                .or_else(|| {
                    cursors
                        .pinned
                        .get(id)
                        .filter(|c| c.routed == self.endpoint.routed())
                        .map(|c| c.owner.as_ref())
                });
            if owner
                .is_some_and(|o| !crate::authorization::access::may_kill(o, database, collection))
            {
                return Err(crate::authorization::access::denied_command(
                    database,
                    "killCursors",
                ));
            }
        }
        for id in ids {
            if cursors.active.get(&id).is_some_and(|cursor| {
                cursor.diagnostic.routed == self.endpoint.routed()
                    && cursor.database == database
                    && cursor.collection == collection
            }) {
                cursors.active.remove(&id);
                killed.push(Bson::Int64(id));
            } else if let Some(cursor) = cursors.pinned.get(&id).filter(|cursor| {
                cursor.routed == self.endpoint.routed()
                    && cursor.database == database
                    && cursor.collection == collection
            }) {
                crate::session_cache::mark_interrupted(&cursor.interrupted, 237);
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
            "Have to pass 1 as 'drop' parameter",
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

fn string<'a>(document: &'a Document, field: &str) -> Result<&'a str> {
    document
        .get_str(field)
        .map_err(|_| type_error(field, "string"))
}

fn boolean(
    document: &Document,
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
    default: bool,
) -> Result<bool> {
    match document.get(field) {
        None => Ok(default),
        Some(Bson::Boolean(value)) => Ok(*value),
        _ => Err(type_error(field, "boolean")),
    }
}

pub(crate) fn cursor_batch_size(options: &Document, default: usize) -> Result<usize> {
    let mut batch_size = default;
    for (field, value) in options {
        if field != "batchSize" {
            return Err(crate::ddl_request::unknown("cursor", field));
        }
        if matches!(value, Bson::Null | Bson::Undefined) {
            continue;
        }
        let count = crate::key::numeric_i64(value)?.ok_or_else(|| {
            crate::ddl_request::wrong_types("cursor.batchSize", value, "double, decimal, long, int")
        })?;
        batch_size = usize::try_from(count).map_err(|_| {
            Error::bad_value(format!(
                "BSON field 'batchSize' value must be >= 0, actual value '{count}'"
            ))
        })?;
    }
    Ok(batch_size)
}

fn find_count(
    document: &Document,
    field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized),
    default: usize,
) -> Result<usize> {
    let value = match document.get(field) {
        None | Some(Bson::Null | Bson::Undefined) => return Ok(default),
        Some(value) => {
            crate::key::numeric_i64(value)?.ok_or_else(|| type_error(field, "number"))?
        }
    };
    usize::try_from(value).map_err(|_| Error::bad_value(format!("{field} must be nonnegative")))
}

fn type_error(field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized), kind: &str) -> Error {
    Error::new(14, "TypeMismatch", format!("{field} must be a {kind}"))
}

fn write_error(index: usize, error: Error, preceding_errors: usize) -> Document {
    error.write_result(index, preceding_errors)
}

fn write_response(
    count: i64,
    errors: Vec<Document>,
    update: Option<(i64, Vec<Document>)>,
) -> Result<Document> {
    // Serialization follows batch execution. A large diagnostic must not
    // prevent later unordered statements from performing their writes.
    for error in &errors {
        // Count metadata as well as the fixed index/code/errmsg fields, without
        // allocating another copy of a potentially oversized message.
        let mut size = 39 + error["errmsg"].as_string_bytes().unwrap().len();
        for (name, value) in error {
            if !matches!(name.as_str(), Some("index") | Some("code") | Some("errmsg")) {
                size += name.len() + 2 + crate::codec::reply_value_size(value)?;
            }
        }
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
    let number = |n: i64| i32::try_from(n).map(Bson::Int32).unwrap_or(Bson::Int64(n));
    let mut response = doc! { "n": number(count) };
    if !errors.is_empty() {
        response.insert("writeErrors", errors);
    }
    if let Some((modified, upserted)) = update {
        if !upserted.is_empty() {
            response.insert("upserted", upserted);
        }
        response.insert("nModified", number(modified));
    }
    response.insert("ok", 1.0);
    Ok(response)
}

fn cursor_response(
    database: &str,
    collection: &str,
    id: i64,
    batch_field: &str,
    batch: Vec<Document>,
    token: Option<Document>,
    partial: bool,
) -> Document {
    // Mongos writes continuation headers before the batch. A find's
    // initial response and a change stream retain the member field order.
    let routed_more = crate::router::active() && batch_field == "nextBatch";
    let mut cursor = Document::new();
    if routed_more {
        cursor.insert("id", id);
        cursor.insert("ns", format!("{database}.{collection}"));
    }
    cursor.insert(batch_field, batch);
    if let Some(token) = token {
        cursor.insert("postBatchResumeToken", token);
    }
    if !routed_more {
        cursor.insert("id", id);
        cursor.insert("ns", format!("{database}.{collection}"));
    }
    if partial {
        cursor.insert("partialResultsReturned", true);
    }
    doc! { "cursor": cursor,"ok": 1.0 }
}

#[cfg(test)]
mod partial_batch_tests {
    use super::*;

    #[test]
    fn incomplete_results_are_marked_inside_every_batch_even_at_exhaustion() {
        for (field, id) in [("firstBatch", 13), ("nextBatch", 13), ("nextBatch", 0)] {
            for partial in [true, false] {
                let rows = vec![doc! {"_id": 17}];
                let result = cursor_response("db", "items", id, field, rows.clone(), None, partial);
                assert!(!result.contains_key("partialResultsReturned"));
                let cursor = result.get_document("cursor").unwrap();
                assert_eq!(cursor.get_i64("id"), Ok(id));
                assert_eq!(cursor.get_str("ns"), Ok("db.items"));
                assert_eq!(
                    cursor.get_array(field).unwrap()[0].as_document(),
                    Some(&rows[0])
                );
                assert_eq!(
                    cursor.get("partialResultsReturned"),
                    partial.then_some(&Bson::Boolean(true))
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "session_maintenance_tests.rs"]
mod session_maintenance_tests;

#[cfg(test)]
#[path = "read_deadline_tests.rs"]
mod read_deadline_tests;

#[cfg(test)]
#[path = "read_concern_tests.rs"]
mod read_concern_tests;

#[cfg(test)]
#[path = "read_preference_tests.rs"]
mod read_preference_tests;

#[cfg(test)]
#[path = "count_builtin_tests.rs"]
mod count_builtin_tests;

#[cfg(test)]
#[path = "group_builtin_tests.rs"]
mod group_builtin_tests;

#[cfg(test)]
#[path = "secondary_explain_tests.rs"]
mod secondary_explain_tests;

#[cfg(test)]
#[path = "multikey_explain_tests.rs"]
mod multikey_explain_tests;

#[cfg(test)]
#[path = "array_access_diagnostic_tests.rs"]
mod array_access_diagnostic_tests;

#[cfg(test)]
#[path = "merge_explain_tests.rs"]
mod merge_explain_tests;

#[cfg(test)]
#[path = "aggregation_replay_tests.rs"]
mod aggregation_replay_tests;
