//! Document storage over the local backend transaction contract.
//! Writes serialize through native certification and application. Read-only
//! commands retain committed native snapshots while releasing the write gate.
use crate::{
    catalog::{Collection, Snapshot, SnapshotWriter},
    error::{Error, Result},
    hint::ScanOrder,
    identifier_index::{self, Tree},
    key::{encode_id, validate_id},
    projection::Projection,
    query::Query,
    update::Update,
    update_value::Clock,
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, Document};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use sto_rocksdb::MAX_KEY_BYTES;

mod authorization;
pub(crate) mod backend;
pub use backend::Worker;
use backend::{Database, Transaction};

pub(crate) mod backup;
pub(crate) mod batch;
mod capped;
pub(crate) mod distributed;
pub(crate) use capped::TailInfo;
pub(crate) mod capped_conversion;
mod capped_notify;
pub(crate) mod catalog_stage;
mod cleanup;
mod collection_stats;
pub(crate) mod compaction;
mod data_size;
pub(crate) mod database_check;
mod database_hash;
mod database_list;
mod database_stats;
mod deletion;
mod find_modify;
pub(crate) mod history;
pub(crate) mod list_catalog;
mod sampling;
pub(crate) mod validate_metadata;
pub(crate) use deletion::DeleteCursor;
mod collection_validation;
mod index_build;
mod index_drop;
pub(crate) use index_drop::DropScope;
mod index_modify;
#[cfg(test)]
mod index_multikey;
mod index_read;
#[cfg(test)]
mod index_selection_tests;
mod index_stats;
mod insert_batch;
mod journal;
mod key_upgrade;
mod oplog;
mod profiler;
mod record_address;
mod record_sequence;
pub(crate) mod reindex;
mod retry;
pub(crate) mod routing;
mod sessions;
mod shard_analysis;
#[cfg(test)]
mod snapshot_read;
mod timeseries;
mod timeseries_activity;
mod timeseries_insert;
pub(crate) mod timeseries_output;
pub(crate) mod ttl;
mod validate;
mod views;
mod write_block;

const RECORD_GENERATION_KIND: u8 = 7;
pub(crate) const RECORD_LOCATOR_ID_KIND: u8 = 8;
pub(crate) const RECORD_LOCATOR_KIND: u8 = 9;
const COLLECTION_REVISION_KIND: u8 = 11;
const CAPPED_USAGE_KIND: u8 = 13;

#[cfg(test)]
pub(crate) struct UpdateStep {
    pub continuation: Option<([u8; 12], Vec<u8>)>,
    pub modified: bool,
    pub inserted: Option<Bson>,
}

// Replica metadata and the physical operation log belong to the Raft
// image. User collections in the local database belong to this voter.
enum Placement {
    Unified,
    ConfigServer,
    Replicated(Arc<Store>),
    MemberLocal,
}

pub struct Store {
    database: Database,
    placement: Placement,
    pub(crate) replica: std::sync::OnceLock<crate::replica::Node>,
    // A monotonic hint prevents an extra catalog snapshot on servers
    // that have never created a nonbinary namespace. Rollback or drop
    // may leave the hint true. Only the catalog supplies an ordering.
    has_collations: AtomicBool,
    has_clustered: AtomicBool,
    open_buckets: Mutex<timeseries_insert::Directory>,
    document_claims: Arc<batch::ClaimTable>,
    reservations: Arc<record_sequence::Reservations>,
    table: u64,
    // An opened, empty database survives until dropDatabase or server restart.
    // This runtime catalog distinguishes rename's missing-database diagnostic.
    gate: Mutex<BTreeSet<String>>,
    clock: Arc<Clock>,
    plan_cache: Arc<Mutex<crate::plan_cache::Cache>>,
    index_usage: index_stats::Registry,
    compactor: compaction::Compactor,
    checks: database_check::Queue,
    backup: Arc<backup::Backup>,
    capped_events: capped_notify::Registry,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        Self::open_role(path.as_ref(), None)
    }

    pub(crate) fn open_config_server(path: impl AsRef<Path>, name: &str) -> Result<Arc<Self>> {
        Self::open_role(path.as_ref(), Some(name))
    }

    pub(crate) fn config_server(&self) -> bool {
        matches!(self.placement, Placement::ConfigServer)
    }

    fn open_role(path: &Path, name: Option<&str>) -> Result<Arc<Self>> {
        if path
            .join("MAKO_REPLICA")
            .try_exists()
            .map_err(sto_rocksdb::Error::from)?
        {
            return Err(Error::new(
                2,
                "BadValue",
                "replicated data requires the configured Mako Raft group",
            ));
        }
        // STO publishes a symlink beside its generation directory. Keep
        // both inside --dbpath and never shadow a pre-generation database.
        if path
            .join("CURRENT")
            .try_exists()
            .map_err(sto_rocksdb::Error::from)?
        {
            return Err(Error::bad_value(
                "legacy database layout at --dbpath, restore into a fresh directory",
            ));
        }
        let (database, table) = Database::open(path.join("documents"))?;
        let placement = if name.is_some() {
            Placement::ConfigServer
        } else {
            Placement::Unified
        };
        let store = Self::from_backend(database, table, placement)?;
        // Bind the role in the database under the same exclusive open as
        // the catalog. A restart must never expose config rows as user data.
        const ROLE: &[u8] = b"\x10configServer";
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, |tx| {
            let saved = tx.inner.get(table, ROLE)?;
            if saved.as_deref() == name.map(str::as_bytes) {
                return Ok(());
            }
            if let (None, Some(name)) = (saved, name) {
                if tx.inner.scan(table, &[0], Some(&[1]), 1)?.is_empty()
                    && tx.restore_replica_time()?.is_none()
                {
                    tx.inner.put(table, ROLE, name.as_bytes())?;
                    return Ok(());
                }
            }
            Err(Error::bad_value(
                "config server role or replica set name does not match the database",
            ))
        })?;
        Ok(store)
    }

    pub(crate) fn open_group(path: &Path, config: raft_host::Config) -> Result<Arc<Self>> {
        let directory = path.join("member-local");
        let documents = path.join("documents");
        // The private store is initialized before the document marker. A
        // repeat of that enrollment must also preserve the voter's local rows.
        let resuming = !config.create
            || sto_rocksdb::control_path(&documents)
                .join("ADOPTING")
                .try_exists()
                .map_err(sto_rocksdb::Error::from)?;
        if resuming
            && !directory
                .join("CURRENT")
                .try_exists()
                .map_err(sto_rocksdb::Error::from)?
        {
            return Err(Error::new(
                2,
                "BadValue",
                "missing member-local/CURRENT, restore this voter's private store before reopening the group",
            ));
        }
        let inspected = backend::raft::inspect(&documents, &config)?;
        // Initialize this directory before starting Raft. A failed reopen
        // must not join the group with a silently empty local database.
        let (private, local_table) = Database::open(directory)?;
        let local = Self::from_backend(private, local_table, Placement::MemberLocal)?;
        // Raft metadata and member-local rows must survive replacement of
        // the replicated STO generation during checkpoint installation.
        let (database, table) = Database::replicated(&documents, config, inspected)?;
        Self::from_backend(database, table, Placement::Replicated(local))
    }

    pub(crate) fn member_local(&self) -> Option<&Arc<Store>> {
        match &self.placement {
            Placement::Replicated(local) => Some(local),
            _ => None,
        }
    }

    pub(crate) fn group(&self) -> Option<&backend::raft::Group> {
        self.database.group()
    }

    pub(crate) fn checkpoint_replica(&self) -> Result<()> {
        if let Some(group) = self.group().filter(|g| g.needs_checkpoint()) {
            // Keep local proposals out of the application queue until the
            // host can apply again. The host itself still serves heartbeats.
            let _gate = self.lock_gate()?;
            if group.needs_checkpoint() {
                group.checkpoint()?;
            }
        }
        Ok(())
    }

    pub(crate) fn remote_apply(&self) {
        // Only the originating server receives the fine-grained changes.
        // Drop local query and bucket hints and wake awaitData readers.
        *self.plan_cache.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        *self.open_buckets.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        self.capped_events.committed(&BTreeSet::new(), true);
    }

    /// In-memory storage for command tests. This has no crash durability,
    /// filesystem statistics, or replication and is never used by the server.
    #[cfg(any(test, feature = "test-memory"))]
    pub fn in_memory() -> Result<Arc<Self>> {
        let (database, table) = Database::in_memory();
        Self::from_backend(database, table, Placement::Unified)
    }

    /// Volatile config server backing for contract tests of the embedded router.
    #[cfg(any(test, feature = "test-memory"))]
    pub fn in_memory_config() -> Result<Arc<Self>> {
        let (database, table) = Database::in_memory();
        Self::from_backend(database, table, Placement::ConfigServer)
    }

    fn from_backend(database: Database, table: u64, placement: Placement) -> Result<Arc<Self>> {
        let replicated = database.group().is_some();
        let (clock, backup) = match &placement {
            Placement::Replicated(local) => (Arc::clone(&local.clock), Arc::clone(&local.backup)),
            _ => (Arc::default(), Arc::default()),
        };
        let store = Arc::new(Self {
            database,
            placement,
            replica: std::sync::OnceLock::new(),
            // Replicated catalog changes can arrive directly on the apply
            // thread. Always consult the catalog for these two hints.
            has_collations: AtomicBool::new(replicated),
            has_clustered: AtomicBool::new(replicated),
            open_buckets: Mutex::default(),
            document_claims: Arc::default(),
            reservations: Arc::default(),
            table,
            gate: Mutex::new(BTreeSet::new()),
            clock,
            plan_cache: Arc::new(Mutex::new(crate::plan_cache::Cache::default())),
            index_usage: index_stats::Registry::default(),
            compactor: compaction::Compactor::default(),
            checks: database_check::Queue::default(),
            backup,
            capped_events: capped_notify::Registry::default(),
        });
        // Only local stores accept pre-replication layouts and upgrades.
        if !replicated {
            store.prepare_record_sequence()?;
            store.upgrade_ordered_keys()?;
            store.prepare_identifier_indexes()?;
            store.prepare_secondary_indexes()?;
        }
        Ok(store)
    }

    pub(crate) fn namespace_ordering(
        &self,
        worker: &mut Worker,
        database: &str,
        collection: Option<&str>,
    ) -> Result<crate::collation::Collation> {
        let Some(name) = collection.filter(|_| self.has_collations.load(AtomicOrdering::Acquire))
        else {
            return Ok(Default::default());
        };
        self.read_transaction(worker, |tx| tx.namespace_ordering(database, name))
    }

    fn prepare_identifier_indexes(&self) -> Result<()> {
        let mut worker = self.attach_worker()?;
        let mut start = vec![0];
        loop {
            let next = self.transaction(&mut worker, |tx| {
                let Some((key, value)) = tx.inner.scan(tx.table, &start, Some(&[1]), 1)?.pop()
                else {
                    return Ok(None);
                };
                let metadata = Collection::decode(&value)?;
                let database_end =
                    key[1..].iter().position(|byte| *byte == 0).ok_or_else(|| {
                        Error::new(1, "InternalError", "invalid catalog namespace")
                    })? + 1;
                let database = std::str::from_utf8(&key[1..database_end])
                    .map_err(|_| Error::new(1, "InternalError", "invalid catalog namespace"))?;
                let active = metadata.database_epoch == tx.database_epoch(database)?;
                if active && metadata.options.get_bool("temp") == Ok(true) {
                    // Only cloneCollectionAsCapped can create a temporary
                    // collection. Startup retires it before registering indexes.
                    tx.queue_collection_cleanup(&metadata)?;
                    tx.inner.delete(tx.table, &key)?;
                    return Ok(Some((key, None)));
                }
                if active {
                    if metadata.clustered() {
                        self.has_clustered.store(true, AtomicOrdering::Release);
                    }
                    if metadata.collation().is_some() || key[database_end + 1..] == *b"system.views"
                    {
                        self.has_collations.store(true, AtomicOrdering::Release);
                    }
                    tx.register_indexes(database, &metadata);
                }
                Ok(Some((key, active.then_some(metadata))))
            })?;
            let Some((key, namespace)) = next else {
                break;
            };
            start = exclusive_after(&key);
            let Some(metadata) = namespace else {
                continue;
            };
            while !self.transaction(&mut worker, |tx| tx.build_identifier_index(&metadata))? {}
        }
        Ok(())
    }

    pub(crate) fn expression_context(&self) -> crate::expression::Context {
        crate::expression::Context::with_cluster_time(self.cluster_time())
    }

    pub(crate) fn cluster_time(&self) -> Option<bson::Timestamp> {
        self.clock.current()
    }

    pub(crate) fn prepare_insert(
        &self,
        document: &Document,
        bypass: bool,
    ) -> Result<crate::insert::Prepared> {
        crate::insert::prepare_with(document, &self.clock, bypass, crate::object_id::for_insert)
    }

    pub(crate) fn update_clock(&self) -> &crate::update_value::Clock {
        &self.clock
    }

    pub(crate) fn replica_clock(&self) -> Arc<Clock> {
        Arc::clone(&self.clock)
    }

    pub fn attach_worker(&self) -> Result<Worker> {
        self.database.attach_worker().map_err(Into::into)
    }

    pub(crate) fn persistent(&self) -> bool {
        matches!(&self.database, Database::Rocks(_))
    }

    /// Reclaim one small batch from a durably dropped collection. The marker
    /// remains until its data is gone, so interruption and restart are safe.
    pub fn reclaim_batch(&self, worker: &mut Worker) -> Result<bool> {
        self.transaction(worker, |tx| {
            // Make progress on both queues so large data deletions cannot
            // starve database catalog cleanup, or vice versa.
            let catalog_progress = tx.reclaim_catalog_batch()?;
            let orphan_progress = self.config_server()
                && tx.reclaim_range(bson::DateTime::now().timestamp_millis())?;
            Ok(tx.reclaim_collection_batch()? || catalog_progress || orphan_progress)
        })
    }

    pub fn transaction<T>(
        &self,
        worker: &mut Worker,
        operation: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.database.check_worker(worker)?;
        let mut open_databases = self.lock_gate()?;
        self.transaction_under_gate(worker, &mut open_databases, operation)
    }

    fn transaction_under_gate<T>(
        &self,
        worker: &mut Worker,
        open_databases: &mut std::sync::MutexGuard<'_, BTreeSet<String>>,
        operation: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut touched = Vec::new();
        let transactional = worker.transaction_number().is_some();
        let (
            result,
            cache_invalidations,
            database_changes,
            capped_changes,
            index_changes,
            journal,
            progress,
            allocated,
        ) = {
            let staged = worker.1.is_some();
            let mut transaction = DocumentTransaction {
                inner: worker.begin()?,
                touched: transactional.then_some(&mut touched),
                record_ids: record_sequence::Allocation::new(&self.reservations),
                placement: &self.placement,
                journal: journal::Journal::new(self.replica.get().map(|node| node.log_term())),
                oplog: crate::replica::oplog::Pending {
                    retain_for_hours: self.replica.get().map_or(0.0, |node| node.oplog.hours()),
                    ..Default::default()
                },
                reserved_time: None,
                table: self.table,
                clock: Arc::clone(&self.clock),
                plan_cache: Arc::clone(&self.plan_cache),
                cache_epoch: self.cache_epoch()?,
                cache_invalidations: Vec::new(),
                capped_changes: BTreeSet::new(),
                index_usage: &self.index_usage,
                has_collations: &self.has_collations,
                has_clustered: &self.has_clustered,
                index_changes: Vec::new(),
                open_databases,
                database_changes: BTreeMap::new(),
                bypass_validation: false,
                multi_update: false,
            };
            let result = match operation(&mut transaction) {
                Ok(result) => result,
                Err(error) => {
                    transaction.inner.rollback();
                    return Err(error);
                }
            };
            if let Err(error) = crate::session_cache::check_interrupt() {
                transaction.inner.rollback();
                return Err(error);
            }
            // A durable prepare survives the document locks owned by its
            // session. The only publisher allowed to write through this
            // fence removes the prepare in the same storage transaction.
            if !staged
                && transaction.inner.logical_write
                && self
                    .replica
                    .get()
                    .and_then(|node| node.shard_peer.as_ref())
                    .is_some_and(|p| p.config)
                && transaction.prepared_transaction()?.is_some()
            {
                transaction.inner.rollback();
                return Err(distributed::busy());
            }
            if transaction.journal.requires_primary() {
                if let Some(node) = self.replica.get() {
                    if let Err(error) = node.check_writable_term().and_then(|_| {
                        // Admission can precede a block, especially for a staged
                        // transaction. Recheck the journal under the commit gate.
                        if crate::replica::active() && !transaction.journal.entries.is_empty() {
                            node.check_user_write()?;
                        }
                        Ok(())
                    }) {
                        transaction.inner.rollback();
                        return Err(error);
                    }
                }
            }
            let progress = if !staged
                && (transaction.inner.logical_write || !transaction.journal.entries.is_empty())
            {
                self.replica
                    .get()
                    .filter(|node| node.initialized())
                    .map(|node| transaction.advance_replica_time().map(|at| (node, at)))
                    .transpose()?
            } else {
                None
            };
            let limit = if progress.is_some()
                && crate::cluster_parameters::may_change(&transaction.journal.entries)
            {
                Some(crate::cluster_parameters::read_limit(&mut transaction)?)
            } else {
                None
            };
            if let Some((_, at)) = progress {
                transaction.publish_log(at)?;
            }
            let DocumentTransaction {
                inner,
                record_ids,
                journal,
                oplog,
                cache_invalidations,
                capped_changes,
                database_changes,
                index_changes,
                ..
            } = transaction;
            if self.replica.get().is_some() || self.group().is_some() {
                inner.commit_replica()?;
            } else {
                inner.commit()?;
            }
            if let Some(node) = self.replica.get() {
                if let Some(limit) = limit {
                    node.read_limit.publish(limit);
                }
                oplog.commit(&node.oplog);
            }
            (
                result,
                cache_invalidations,
                database_changes,
                capped_changes,
                index_changes,
                journal,
                progress,
                record_ids.last,
            )
        };
        if let Some((node, at)) = progress {
            if self.group().is_none() {
                node.history
                    .remember(worker.capture_point(at).ok(), node.limits.window());
            }
            node.committed(at);
        }
        if let Some(batch) = &mut worker.1 {
            batch.unclaimed.extend(touched);
            if let Some(highest) = allocated {
                batch.reservation = Some(self.reservations.reserve(highest));
            }
            let base = batch.entries.len();
            batch.images.extend(
                journal
                    .images
                    .into_iter()
                    .map(|(index, row)| (index + base, row)),
            );
            batch.entries.extend(journal.entries);
            batch.cache_invalidations.extend(cache_invalidations);
            batch.capped_changes.extend(capped_changes);
            batch.index_changes.extend(index_changes);
            batch.database_changes.extend(database_changes);
            return Ok(result);
        }
        self.capped_events
            .committed(&capped_changes, !cache_invalidations.is_empty());
        self.index_usage.publish(index_changes);
        if !cache_invalidations.is_empty() {
            self.retire_bucket_stats(&cache_invalidations);
            if let Some(node) = self.replica.get() {
                node.sampler.invalidate(&cache_invalidations);
            }
            let mut cache = self
                .plan_cache
                .lock()
                .map_err(|_| Error::new(1, "InternalError", "plan cache is poisoned"))?;
            for change in &cache_invalidations {
                cache.invalidate(change);
            }
        }
        for (name, present) in database_changes {
            if present {
                open_databases.insert(name);
            } else {
                open_databases.remove(&name);
            }
        }
        Ok(result)
    }

    pub(crate) fn fence_primary(&self, change: impl FnOnce()) -> Result<()> {
        let _gate = self.lock_catalog()?;
        change();
        Ok(())
    }

    fn lock_catalog(&self) -> Result<std::sync::MutexGuard<'_, BTreeSet<String>>> {
        loop {
            crate::session_cache::check_interrupt()?;
            match self.gate.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(Error::new(1, "InternalError", "document store is poisoned"));
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    }

    fn cache_epoch(&self) -> Result<Arc<crate::plan_cache::filters::Snapshot>> {
        Ok(self
            .plan_cache
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "plan cache is poisoned"))?
            .epoch())
    }

    pub(crate) fn read_transaction<T>(
        &self,
        worker: &mut Worker,
        operation: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.database.check_worker(worker)?;
        // Catalog presence and plan-cache epoch correspond to the same native
        // position. Release this gate before running any query expressions.
        let (inner, open_databases, cache_epoch) = {
            let open = self.lock_catalog()?;
            (
                worker.begin_snapshot_read()?,
                open.clone(),
                self.cache_epoch()?,
            )
        };
        let (result, opened) = {
            let mut transaction = DocumentTransaction {
                inner,
                touched: None,
                record_ids: record_sequence::Allocation::new(&self.reservations),
                placement: &self.placement,
                journal: journal::Journal::default(),
                oplog: Default::default(),
                reserved_time: None,
                table: self.table,
                clock: Arc::clone(&self.clock),
                plan_cache: Arc::clone(&self.plan_cache),
                cache_epoch,
                cache_invalidations: Vec::new(),
                capped_changes: BTreeSet::new(),
                index_usage: &self.index_usage,
                has_collations: &self.has_collations,
                has_clustered: &self.has_clustered,
                index_changes: Vec::new(),
                open_databases: &open_databases,
                database_changes: BTreeMap::new(),
                bypass_validation: false,
                multi_update: false,
            };
            let result = match operation(&mut transaction) {
                Ok(result) => result,
                Err(error) => {
                    transaction.inner.rollback();
                    return Err(error);
                }
            };
            if let Err(error) = crate::session_cache::check_interrupt() {
                transaction.inner.rollback();
                return Err(error);
            }
            debug_assert!(transaction.cache_invalidations.is_empty());
            debug_assert!(transaction.index_changes.is_empty());
            let mut opened = Vec::new();
            for (name, present) in std::mem::take(&mut transaction.database_changes) {
                debug_assert!(present);
                let epoch = transaction.database_epoch(&name)?;
                opened.push((name, epoch));
            }
            transaction.inner.complete_read_only()?;
            (result, opened)
        };
        // A first read after restart remembers the opened database. Do not
        // resurrect runtime presence if dropDatabase committed during the read.
        if !opened.is_empty() && worker.1.is_none() {
            let mut open = self.lock_catalog()?;
            let mut current = worker.begin_snapshot_read()?;
            let mut names = Vec::new();
            for (name, before) in opened {
                let now = current
                    .get(self.table, &database_key(&name)?)?
                    .map(|bytes| {
                        bytes.try_into().map_err(|_| {
                            Error::new(1, "InternalError", "invalid database generation record")
                        })
                    })
                    .transpose()?
                    .unwrap_or([0; 12]);
                if before == now {
                    names.push(name);
                }
            }
            current.complete_read_only()?;
            for name in names {
                open.insert(name);
            }
        }
        Ok(result)
    }
}

fn finish_snapshot_read<T>(transaction: Transaction<'_>, result: Result<T>) -> Result<T> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            transaction.rollback();
            return Err(error);
        }
    };
    crate::session_cache::check_interrupt()?;
    transaction.complete_read_only()?;
    Ok(result)
}

pub struct DocumentTransaction<'worker> {
    inner: Transaction<'worker>,
    touched: Option<&'worker mut Vec<batch::DocumentKey>>,
    record_ids: record_sequence::Allocation<'worker>,
    placement: &'worker Placement,
    journal: journal::Journal,
    oplog: crate::replica::oplog::Pending,
    reserved_time: Option<bson::Timestamp>,
    table: u64,
    clock: Arc<Clock>,
    plan_cache: Arc<Mutex<crate::plan_cache::Cache>>,
    cache_epoch: Arc<crate::plan_cache::filters::Snapshot>,
    cache_invalidations: Vec<crate::plan_cache::Invalidation>,
    capped_changes: BTreeSet<[u8; 12]>,
    index_usage: &'worker index_stats::Registry,
    has_collations: &'worker AtomicBool,
    has_clustered: &'worker AtomicBool,
    index_changes: Vec<index_stats::Change>,
    open_databases: &'worker BTreeSet<String>,
    database_changes: BTreeMap<String, bool>,
    bypass_validation: bool,
    pub(crate) multi_update: bool,
}

impl DocumentTransaction<'_> {
    // The commit timestamp and the records it covers share a single STO
    // decision. Never advertise a reserved time until apply succeeds.
    const REPLICA_TIME: &'static [u8] = b"\x10opTime";
    const QUERY_SETTINGS: &'static [u8] = b"\x10querySettings";

    pub(crate) fn load_query_settings(&mut self) -> Result<Option<Document>> {
        self.inner
            .get(self.table, Self::QUERY_SETTINGS)?
            .map(decode_document)
            .transpose()
    }

    pub(crate) fn save_query_settings(&mut self, catalog: &[u8]) -> Result<()> {
        self.advance_replica_time()?;
        self.inner.put(self.table, Self::QUERY_SETTINGS, catalog)?;
        Ok(())
    }

    const ELECTION: &'static [u8] = b"\x10election";
    #[cfg(target_os = "linux")]
    const OUTPUT_KEY: &'static [u8] = b"\x10primaryOutput";

    #[cfg(target_os = "linux")]
    pub(crate) fn primary_output_key(&mut self) -> Result<ring::hmac::Key> {
        let secret = self
            .inner
            .get(self.table, Self::OUTPUT_KEY)?
            .filter(|s| s.len() == 32)
            .ok_or_else(|| Error::new(189, "PrimarySteppedDown", "No primary exists currently"))?;
        Ok(ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret))
    }

    pub(crate) fn record_election(
        &mut self,
        at: bson::Timestamp,
        previous: bson::Timestamp,
    ) -> Result<()> {
        // Rotate the local transport key in the same Raft decision as the
        // election. This private record never appears in BSON or the oplog.
        #[cfg(target_os = "linux")]
        {
            use ring::rand::SecureRandom;
            let mut key = zeroize::Zeroizing::new([0u8; 32]);
            ring::rand::SystemRandom::new()
                .fill(key.as_mut())
                .map_err(|_| {
                    Error::new(
                        1,
                        "InternalError",
                        "cannot initialize primary output transport",
                    )
                })?;
            self.inner.put(self.table, Self::OUTPUT_KEY, key.as_ref())?;
        }
        self.inner.put(
            self.table,
            Self::ELECTION,
            &crate::codec::encode(&doc! {"at":at,"previous":previous})?,
        )?;
        Ok(())
    }

    pub(crate) fn replica_election(&mut self) -> Result<(bson::Timestamp, bson::Timestamp)> {
        let invalid = || {
            Error::new(
                93,
                "InvalidReplicaSetConfig",
                "missing or invalid durable election",
            )
        };
        let row = self
            .inner
            .get(self.table, Self::ELECTION)?
            .ok_or_else(invalid)?;
        let record = decode_document(row)?;
        Ok((
            record.get_timestamp("at").map_err(|_| invalid())?,
            record.get_timestamp("previous").map_err(|_| invalid())?,
        ))
    }

    pub(crate) fn advance_replica_time(&mut self) -> Result<bson::Timestamp> {
        if let Some(at) = self.reserved_time {
            return Ok(at);
        }
        self.journal.reserve(&self.clock)?;
        let at = self.clock.timestamp()?;
        self.inner.put(
            self.table,
            Self::REPLICA_TIME,
            &crate::codec::encode(&doc! {"ts":at})?,
        )?;
        self.reserved_time = Some(at);
        Ok(at)
    }

    pub(crate) fn restore_replica_time(&mut self) -> Result<Option<bson::Timestamp>> {
        let Some(value) = self.inner.get(self.table, Self::REPLICA_TIME)? else {
            return Ok(None);
        };
        let at = decode_document(value)?
            .get_timestamp("ts")
            .map_err(|_| Error::new(1, "InternalError", "invalid replica set operation time"))?;
        self.clock.observe(at);
        Ok(Some(at))
    }

    pub(crate) fn capture_read_snapshot(&mut self) -> Result<backend::ReadSnapshot> {
        self.inner.capture_read_snapshot().map_err(Into::into)
    }

    pub(crate) fn with_read_snapshot<T>(
        &mut self,
        snapshot: &backend::ReadSnapshot,
        operation: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let previous = self.inner.replace_read_snapshot(Some(snapshot.clone()))?;
        let result = operation(self);
        let restored = self.inner.replace_read_snapshot(previous);
        match result {
            Ok(value) => {
                restored?;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }
}

pub struct ScanBatch {
    pub rows: Vec<(Vec<u8>, Document)>,
    pub has_more: bool,
}

#[cfg(test)]
pub(crate) struct DeletedBatch {
    pub after: Option<Vec<u8>>,
    pub count: usize,
    pub exhausted: bool,
}

pub(crate) type BufferedRow = (Vec<u8>, Document);

/// The physical key can be reused after deletion. The incarnation remains
/// stable across updates, including for records written before this format.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct RecordRef {
    key: Vec<u8>,
    generation: Option<[u8; 12]>,
}

/// Decode the signed portion of a sequence address. Callers expose this
/// value only for catalogs that actually use sequence keys.
pub(crate) fn record_id(key: &[u8]) -> Option<i64> {
    Some(i64::from_be_bytes(key.get(17..)?.try_into().ok()?))
}

impl RecordRef {
    /// All index entries for one collection refer to the same ordered
    /// record keys, even when the indexes encode different BSON types.
    pub(crate) fn address(&self) -> &[u8] {
        &self.key
    }

    pub(crate) fn record_id(&self) -> Option<i64> {
        record_id(&self.key)
    }

    pub(crate) fn into_parts(self) -> (Vec<u8>, Option<[u8; 12]>) {
        (self.key, self.generation)
    }

    pub(crate) fn from_parts(key: Vec<u8>, generation: Option<[u8; 12]>) -> Self {
        Self { key, generation }
    }

    pub(crate) fn from_dedup_key(bytes: &[u8]) -> Result<Self> {
        let invalid = || Error::new(1, "InternalError", "invalid buffered record identity");
        match bytes {
            [0, key @ ..] => Ok(Self::from_parts(key.to_vec(), None)),
            [1, rest @ ..] if rest.len() >= 12 => {
                let (generation, key) = rest.split_at(12);
                Ok(Self::from_parts(
                    key.to_vec(),
                    Some(generation.try_into().map_err(|_| invalid())?),
                ))
            }
            _ => Err(invalid()),
        }
    }

    pub(crate) fn dedup_key(&self) -> Vec<u8> {
        let mut key = Vec::with_capacity(self.key.len() + 13);
        key.push(u8::from(self.generation.is_some()));
        if let Some(generation) = self.generation {
            key.extend(generation);
        }
        key.extend(&self.key);
        key
    }
}

pub(crate) struct CursorScan<'a> {
    pub index_skip: usize,
    pub limit: usize,
    pub budget: crate::cursor_batch::Budget,
    pub pending: Option<BufferedRow>,
    pub identifier: bool,
    pub bounds: Option<Arc<crate::index_bounds::Bounds>>,
    pub branches: Option<&'a mut crate::index_branches::Cursor>,
}

pub(crate) struct Scan<'a> {
    pub order: ScanOrder,
    pub bounds: Option<&'a crate::index_bounds::Bounds>,
    pub branches: Option<&'a mut crate::index_branches::Cursor>,
}

pub(crate) struct IdentifierScan<'a> {
    pub after: Option<&'a [u8]>,
    pub reverse: bool,
    pub bounds: Option<&'a crate::index_bounds::Bounds>,
    pub branches: Option<&'a mut crate::index_branches::Cursor>,
}

impl From<ScanOrder> for Scan<'_> {
    fn from(order: ScanOrder) -> Self {
        Self {
            order,
            bounds: None,
            branches: None,
        }
    }
}

// Internal records can wrap a legal 16 MiB user document plus replication
// metadata. Keep the generated identifier allowance for ordinary collections.
fn stored_limit(database: &str, collection: &str) -> usize {
    match (database, collection) {
        ("local", crate::replica::OPLOG) | ("config", "system.preimages") => {
            crate::MAX_BSON_BYTES + 16 * 1024
        }
        _ => crate::insert::MAX_STORED_BYTES,
    }
}

fn scanned_document(value: &[u8], limit: usize) -> Result<Document> {
    if value.len() > limit {
        return Err(Error::new(
            1,
            "InternalError",
            "stored document exceeds the collection size allowance",
        ));
    }
    crate::explain::examined_document(false);
    decode_document(value)
}

struct BatchCollector<F> {
    batch: ScanBatch,
    budget: crate::cursor_batch::Budget,
    pending: Option<BufferedRow>,
    limit: usize,
    stored_limit: usize,
    transform: F,
}

impl<F: FnMut(Document, Option<i64>) -> Result<Option<Document>>> BatchCollector<F> {
    fn new(
        limit: usize,
        budget: crate::cursor_batch::Budget,
        stored_limit: usize,
        transform: F,
    ) -> Self {
        Self {
            batch: ScanBatch {
                rows: Vec::new(),
                has_more: false,
            },
            budget,
            pending: None,
            limit,
            stored_limit,
            transform,
        }
    }

    fn visit(&mut self, key: &[u8], value: &[u8]) -> Result<bool> {
        crate::session_cache::check_interrupt()?;
        // Lookahead never evaluates a projection beyond the requested count.
        if self.batch.rows.len() == self.limit {
            self.batch.has_more = true;
            return Ok(false);
        }
        let row = scanned_document(value, self.stored_limit)?;
        let Some(document) = (self.transform)(row, record_id(key))? else {
            return Ok(true);
        };
        self.append(key, document)
    }

    fn append(&mut self, key: &[u8], document: Document) -> Result<bool> {
        let length = crate::codec::encode(&document)
            .map_err(|error| Error::new(1, "InternalError", error.to_string()))?
            .len();
        if !self.budget.accepts(length) {
            // The query has already produced this result. Keep its projected
            // value even if the stored row changes before the next getMore.
            self.pending = Some((key.to_vec(), document));
            self.batch.has_more = true;
            return Ok(false);
        }
        self.budget.push(length);
        self.batch.rows.push((key.to_vec(), document));
        Ok(true)
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn index_filters(&self) -> &crate::plan_cache::filters::Snapshot {
        &self.cache_epoch
    }

    pub(crate) fn queue_cache_change(&mut self, change: crate::plan_cache::filters::Change) {
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Command(Box::new(change)));
    }

    pub(crate) fn plan_cache(&self) -> Result<crate::plan_cache::Access<'_>> {
        let cache = self
            .plan_cache
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "plan cache is poisoned"))?;
        Ok(crate::plan_cache::Access::new(
            cache,
            Arc::clone(&self.cache_epoch),
        ))
    }

    pub(crate) fn plan_cache_namespace(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<crate::plan_cache::Namespace>> {
        // These database names are accepted for reads but cannot be created.
        // Avoid applying the catalog writer's stricter namespace validation.
        if database.contains('$') {
            return Ok(None);
        }
        Ok(self
            .lookup_collection(database, collection)?
            .map(|metadata| crate::plan_cache::Namespace {
                database: database.into(),
                collection: collection.into(),
                generation: metadata.generation,
            }))
    }

    pub(crate) fn namespace_ordering(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<crate::collation::Collation> {
        if !self.has_collations.load(AtomicOrdering::Acquire) {
            return Ok(Default::default());
        }
        match self.lookup_collection(database, collection) {
            Ok(Some(metadata)) => metadata.ordering(),
            Ok(None) => Ok(Default::default()),
            Err(error) if error.code == 166 => self
                .view_definition(database, collection)?
                .map(|view| view.ordering())
                .transpose()
                .map(Option::unwrap_or_default),
            Err(error) => Err(error),
        }
    }

    fn lookup_collection(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<Collection>> {
        let metadata = self.catalog_entry(database, collection)?;
        if metadata.is_none() {
            self.reject_view(database, collection)?;
        }
        Ok(metadata)
    }

    fn catalog_entry(&mut self, database: &str, collection: &str) -> Result<Option<Collection>> {
        if crate::router::unregistered(database) {
            return Ok(None);
        }
        // Catalog reads accept '$' and long names that creation rejects.
        let mut key = catalog_prefix(database)?;
        key.extend(collection.as_bytes());
        if key.len() > MAX_KEY_BYTES {
            return Ok(None);
        }
        let epoch = self.database_epoch(database)?;
        let Some(bytes) = self.inner.get(self.table, &key)? else {
            return Ok(None);
        };
        let metadata = Collection::decode(&bytes)?;
        if metadata.database_epoch != epoch {
            return Ok(None);
        }
        Ok(Some(metadata))
    }

    fn build_identifier_index(&mut self, metadata: &Collection) -> Result<bool> {
        let mut tree = Tree::primary(&mut self.inner, self.table, metadata, false)?;
        let root = match tree.root()? {
            Some(root) => root,
            None => tree.initialize(false)?,
        };
        if root.ready {
            return Ok(true);
        }
        let (mut start, upper) = scan_range(&metadata.id, root.after.as_deref())?;
        for _ in 0..4 {
            let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop()
            else {
                let mut tree = Tree::primary(&mut self.inner, self.table, metadata, false)?;
                let mut root = tree.root()?.expect("index build root");
                root.ready = true;
                root.after = None;
                tree.save_root(&root)?;
                return Ok(true);
            };
            let mut tree = Tree::primary(&mut self.inner, self.table, metadata, false)?;
            tree.insert(&decode_document(&value)?, &key)?;
            let mut root = tree.root()?.expect("index build root");
            root.after = Some(key.clone());
            tree.save_root(&root)?;
            start = exclusive_after(&key);
        }
        Ok(false)
    }

    pub fn create_collection(&mut self, database: &str, collection: &str) -> Result<()> {
        self.metadata(database, collection, true)?;
        Ok(())
    }

    fn metadata(
        &mut self,
        database: &str,
        collection: &str,
        create: bool,
    ) -> Result<Option<Collection>> {
        self.metadata_for_create(database, collection, create, false)
    }

    fn metadata_for_create(
        &mut self,
        database: &str,
        collection: &str,
        create: bool,
        timeseries: bool,
    ) -> Result<Option<Collection>> {
        self.metadata_with_identity(database, collection, create, timeseries, None)
    }

    fn metadata_with_identity(
        &mut self,
        database: &str,
        collection: &str,
        create: bool,
        timeseries: bool,
        identity: Option<bson::Uuid>,
    ) -> Result<Option<Collection>> {
        if create {
            self.writable(database, collection)?;
        } else if crate::router::unregistered(database) {
            return Ok(None);
        }
        let key = catalog_key(database, collection)?;
        let epoch = self.database_epoch(database)?;
        if let Some(value) = self.inner.get(self.table, &key)? {
            let metadata = Collection::decode(&value)?;
            if metadata.database_epoch == epoch {
                self.mark_database_open(database);
                return Ok(Some(metadata));
            }
            if create {
                self.queue_collection_cleanup(&metadata)?;
            }
        }
        self.reject_view(database, collection)?;
        if !create {
            return Ok(None);
        }
        if !timeseries && crate::timeseries::is_bucket(collection) {
            return Err(crate::timeseries::reserved());
        }
        self.route_database(database)?;
        let mut metadata = Collection::new();
        if let Some(uuid) = identity {
            metadata.uuid = uuid;
        }
        metadata.database_epoch = epoch;
        self.inner.put(self.table, &key, &metadata.encode()?)?;
        Tree::new(&mut self.inner, self.table, metadata.identifier, false).initialize(true)?;
        self.register_indexes(database, &metadata);
        self.mark_database_open(database);
        self.journal.created(database, collection, &metadata);
        Ok(Some(metadata))
    }

    fn mark_database_open(&mut self, database: &str) {
        if !self.open_databases.contains(database)
            || self.database_changes.get(database) == Some(&false)
        {
            self.database_changes.insert(database.into(), true);
        }
    }

    pub(crate) fn database_exists(&mut self, database: &str) -> Result<bool> {
        if let Some(present) = self.database_changes.get(database) {
            return Ok(*present);
        }
        if self.open_databases.contains(database) {
            return Ok(true);
        }
        let prefix = catalog_prefix(database)?;
        let upper = prefix_successor(&prefix);
        let epoch = self.database_epoch(database)?;
        let mut start = prefix;
        while let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop() {
            crate::session_cache::check_interrupt()?;
            if Collection::decode(&value)?.database_epoch == epoch {
                return Ok(true);
            }
            start = exclusive_after(&key);
        }
        Ok(false)
    }

    fn database_epoch(&mut self, database: &str) -> Result<[u8; 12]> {
        if matches!(self.placement, Placement::MemberLocal) && database != "local" {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "cannot access a replicated database through member-local storage",
            ));
        }
        let key = database_key(database)?;
        match self.inner.get(self.table, &key)? {
            None => Ok([0; 12]),
            Some(value) => value
                .try_into()
                .map_err(|_| Error::new(1, "InternalError", "invalid database generation record")),
        }
    }

    pub fn drop_database(&mut self, database: &str) -> Result<()> {
        if matches!(self.placement, Placement::ConfigServer) {
            if crate::router::active()
                && (crate::router::unregistered(database) || !self.known_database(database)?)
            {
                return Ok(());
            }
            if crate::router::active() || matches!(database, "admin" | "config" | "local") {
                self.drop_routing_database(database)?;
            }
        }
        if matches!(database, "local" | "config") {
            self.writable(
                database,
                if database == "local" {
                    crate::replica::OPLOG
                } else {
                    "transactions"
                },
            )?;
        }
        if self.journal.enabled(database, "") {
            self.visit_collections(database, |tx, name, meta| {
                if tx.journal.enabled(database, name) {
                    tx.log_drop(database, name, &meta)?;
                }
                Ok(())
            })?;
        }
        self.remove_sampling_database(database)?;
        let previous = self.database_epoch(database)?;
        let mut marker = vec![4];
        marker.extend(database.as_bytes());
        marker.push(0);
        marker.extend(previous);
        // The epoch and cleanup job commit together. Every old collection
        // becomes invisible in this transaction, regardless of catalog size.
        self.inner.put(
            self.table,
            &database_key(database)?,
            &ObjectId::new().bytes(),
        )?;
        self.inner.put(self.table, &marker, &[])?;
        self.database_changes.insert(database.into(), false);
        self.journal.drop_database(database);
        self.index_changes
            .push(index_stats::Change::DropDatabase(database.into()));
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Database(database.into()));
        Ok(())
    }

    fn queue_collection_cleanup(&mut self, metadata: &Collection) -> Result<()> {
        for tree in cleanup::trees(metadata) {
            self.queue_cleanup(tree)?;
        }
        Ok(())
    }

    fn queue_cleanup(&mut self, id: &[u8; 12]) -> Result<()> {
        let mut marker = vec![2];
        marker.extend(id);
        self.inner.put(self.table, &marker, &[])?;
        Ok(())
    }

    fn reclaim_catalog_batch(&mut self) -> Result<bool> {
        let Some((marker, resume)) = self.inner.scan(self.table, &[4], Some(&[5]), 1)?.pop() else {
            return Ok(false);
        };
        let invalid = || Error::new(1, "InternalError", "invalid database cleanup marker");
        let split = marker
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(invalid)?;
        let database = std::str::from_utf8(&marker[1..split]).map_err(|_| invalid())?;
        let epoch: [u8; 12] = marker[split + 1..].try_into().map_err(|_| invalid())?;
        let prefix = catalog_prefix(database)?;
        let upper = prefix_successor(&prefix);
        let mut start = if resume.is_empty() {
            prefix.clone()
        } else {
            resume
        };
        if !start.starts_with(&prefix) || start >= upper {
            return Err(invalid());
        }
        for _ in 0..4 {
            let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop()
            else {
                self.inner.delete(self.table, &marker)?;
                return Ok(true);
            };
            let metadata = Collection::decode(&value)?;
            if metadata.database_epoch == epoch {
                self.inner.delete(self.table, &key)?;
                self.queue_collection_cleanup(&metadata)?;
            }
            start = exclusive_after(&key);
        }
        self.inner.put(self.table, &marker, &start)?;
        Ok(true)
    }

    pub fn collection_generation(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<[u8; 12]>> {
        Ok(self
            .collection_scan_identity(database, collection)?
            .map(|(generation, _)| generation))
    }

    pub(crate) fn collection_scan_identity(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<([u8; 12], [u8; 12])>> {
        Ok(self
            .metadata(database, collection, false)?
            .map(|collection| (collection.generation, collection.identifier)))
    }

    pub(crate) fn collection_read_identity(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<([u8; 12], bson::Uuid)>> {
        Ok(self
            .lookup_collection(database, collection)?
            .map(|collection| (collection.generation, collection.uuid)))
    }

    /// Read only the bounded count and BSON sizes used to choose a lookup
    /// snapshot. Execution reads the actual rows later, including after batch 0.
    pub(crate) fn lookup_snapshot_eligible(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<bool> {
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return Ok(false);
        };
        let (start, upper) = scan_range(&metadata.id, None)?;
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut eligible = true;
        let mut error = None;
        self.inner
            .visit_read_only(self.table, &start, Some(&upper), false, |_, value| {
                if let Err(problem) = crate::session_cache::check_interrupt() {
                    error = Some(problem);
                    return false;
                }
                count += 1;
                bytes = bytes.saturating_add(value.len());
                eligible = count <= 10_000 && bytes <= 100 * 1024 * 1024;
                eligible
            })?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok(eligible)
    }

    pub fn drop_collection(&mut self, database: &str, collection: &str) -> Result<bool> {
        Ok(self
            .drop_collection_index_count(database, collection)?
            .is_some())
    }

    pub(crate) fn drop_collection_index_count(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Option<usize>> {
        self.writable_namespace(database, collection)?;
        let Some(metadata) = self.metadata(database, collection, false)? else {
            // A previous shard-local drop may have removed only the data.
            if crate::router::active() {
                self.drop_routing_collection(database, collection)?;
            }
            return Ok(None);
        };
        if matches!(self.placement, Placement::ConfigServer) && !crate::router::active() {
            if let Some(row) = self.routing_entry(database, collection)? {
                routing::replacement::idle(&row)?;
            }
        } else {
            self.drop_routing_collection(database, collection)?;
        }
        self.queue_collection_cleanup(&metadata)?;
        self.detach_physical(database, collection, &metadata)?;
        if self.journal.enabled(database, collection) {
            self.log_drop(database, collection, &metadata)?;
        }
        Ok(Some(metadata.index_count(collection)))
    }

    // The caller schedules reclamation in this transaction. A migration
    // defers physical deletion while a drop queues the trees immediately.
    fn detach_physical(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
    ) -> Result<()> {
        self.inner
            .delete(self.table, &catalog_key(database, collection)?)?;
        self.remove_sampling(database, collection)?;
        self.forget_indexes(database, metadata);
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Drop(
                database.into(),
                collection.into(),
            ));
        Ok(())
    }

    pub fn rename_collection(
        &mut self,
        source: (&str, &str),
        target: (&str, &str),
        drop_target: bool,
    ) -> Result<()> {
        self.writable_namespace(source.0, source.1)?;
        self.writable_namespace(target.0, target.1)?;
        let from_bucket = crate::timeseries::is_bucket(source.1);
        let to_bucket = crate::timeseries::is_bucket(target.1);
        if from_bucket != to_bucket {
            let (from, to) = if from_bucket {
                ("timeseries buckets", "non timeseries buckets")
            } else {
                ("non timeseries buckets", "timeseries buckets")
            };
            return Err(Error::new(
                20,
                "IllegalOperation",
                format!(
                    "Cannot rename {from} collection '{}.{}' to a {to} namespace '{}.{}'.",
                    source.0, source.1, target.0, target.1
                ),
            ));
        }
        if self.view_definition(source.0, source.1)?.is_some() {
            return Err(Error::new(
                166,
                "CommandNotSupportedOnView",
                format!("cannot rename view: {}.{}", source.0, source.1),
            ));
        }
        if self.view_definition(target.0, target.1)?.is_some() {
            return Err(Error::new(
                48,
                "NamespaceExists",
                format!(
                    "a view already exists with that name: {}.{}",
                    target.0, target.1
                ),
            ));
        }
        let from = catalog_key(source.0, source.1)?;
        let to = catalog_key(target.0, target.1)?;
        if from == to {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Can't rename a collection to itself",
            ));
        }
        let mut metadata = match self.metadata(source.0, source.1, false)? {
            Some(metadata) => metadata,
            None => {
                let message = if self.database_exists(source.0)? {
                    format!("Source collection {}.{} does not exist", source.0, source.1)
                } else {
                    format!("Database {} does not exist or is drop pending", source.0)
                };
                return Err(Error::new(26, "NamespaceNotFound", message));
            }
        };
        let building = || {
            Error::new(
                12587,
                "BackgroundOperationInProgressForNamespace",
                "an index build is currently running for the collection",
            )
        };
        if metadata.indexes.iter().any(|index| index.build.is_some()) {
            return Err(building());
        }
        let target_metadata = self.metadata(target.0, target.1, false)?;
        if target_metadata.is_some() && !drop_target {
            return Err(Error::new(48, "NamespaceExists", "target namespace exists"));
        }
        if target_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.indexes.iter().any(|index| index.build.is_some()))
        {
            return Err(building());
        }
        // A target from a dropped database is invisible but still needs its
        // data reclaimed when this rename replaces its catalog slot.
        if let Some(value) = self.inner.get(self.table, &to)? {
            self.queue_collection_cleanup(&Collection::decode(&value)?)?;
        }
        self.route_database(target.0)?;
        self.rename_routing_collection(source, target)?;
        self.remove_sampling(source.0, source.1)?;
        self.remove_sampling(target.0, target.1)?;
        metadata.database_epoch = self.database_epoch(target.0)?;
        metadata.options.remove("temp");
        use crate::catalog::CatalogOrder;
        metadata.order = match metadata.order {
            CatalogOrder::Initial | CatalogOrder::RenamedWithoutIndexes => {
                CatalogOrder::RenamedWithoutIndexes
            }
            _ => CatalogOrder::Renamed,
        };
        if let Some(existing) = &target_metadata {
            self.forget_indexes(target.0, existing);
        }
        if source.0 != target.0 {
            self.forget_indexes(source.0, &metadata);
            metadata.generation = ObjectId::new().bytes();
            metadata.uuid = bson::Uuid::new();
            self.register_indexes(target.0, &metadata);
        }
        self.inner.delete(self.table, &from)?;
        self.inner.put(self.table, &to, &metadata.encode()?)?;
        if self.journal.enabled(source.0, source.1) {
            let mut body = doc! {"renameCollection":format!("{}.{}",source.0,source.1),"to":format!("{}.{}",target.0,target.1),"stayTemp":false};
            if let Some(existing) = target_metadata {
                body.insert("dropTarget", existing.uuid);
            }
            self.journal.command(source.0, &metadata, body);
        }
        self.mark_database_open(target.0);
        if source.0 == target.0 {
            self.cache_invalidations
                .push(crate::plan_cache::Invalidation::Rename(
                    source.0.into(),
                    source.1.into(),
                    target.1.into(),
                ));
        } else {
            for (database, collection) in [source, target] {
                self.cache_invalidations
                    .push(crate::plan_cache::Invalidation::Drop(
                        database.into(),
                        collection.into(),
                    ));
            }
        }
        Ok(())
    }

    fn visit_collections(
        &mut self,
        database: &str,
        mut visit: impl FnMut(&mut Self, &str, Collection) -> Result<()>,
    ) -> Result<()> {
        let prefix = catalog_prefix(database)?;
        let epoch = self.database_epoch(database)?;
        let upper = prefix_successor(&prefix);
        let mut start = prefix.clone();
        while let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop() {
            crate::session_cache::check_interrupt()?;
            start = exclusive_after(&key);
            let metadata = Collection::decode(&value)?;
            if metadata.database_epoch != epoch {
                continue;
            }
            let name = std::str::from_utf8(&key[prefix.len()..])
                .map_err(|_| Error::new(1, "InternalError", "invalid catalog namespace"))?;
            visit(self, name, metadata)?;
        }
        Ok(())
    }

    pub(crate) fn list_collections(
        &mut self,
        database: &str,
        filter: &Document,
        name_only: bool,
    ) -> Result<Snapshot> {
        let mut snapshot = SnapshotWriter::new()?;
        self.append_collections(database, filter, name_only, &mut snapshot)?;
        snapshot.finish()
    }

    pub(crate) fn append_collections(
        &mut self,
        database: &str,
        filter: &Document,
        name_only: bool,
        snapshot: &mut SnapshotWriter,
    ) -> Result<()> {
        let query = Query::parse_unoptimized(
            filter,
            &crate::expression::Context::with_cluster_time(self.clock.current()),
        )?;
        if crate::router::unregistered(database) {
            return Ok(());
        }
        let mut emit = |mut information: Document| -> Result<()> {
            if query.matches(&information)? {
                if name_only {
                    information.remove("options");
                    information.remove("info");
                    information.remove("idIndex");
                }
                snapshot.push(&information)?;
            }
            Ok(())
        };
        // An exact binary name is a pair of point reads. Avoid decoding the
        // validators and index catalogs of unrelated collections on each poll.
        let visible = |name: &str| crate::authorization::access::may_see_collection(database, name);
        if let Some(name) = filter
            .get_str("name")
            .ok()
            .filter(|_| crate::collation::simple())
        {
            if visible(name) {
                if let Some(view) = self.view_definition(database, name)? {
                    emit(self.view_information(database, &view)?)?;
                } else if let Some(metadata) = self.catalog_entry(database, name)? {
                    emit(metadata.information(name))?;
                }
            }
        } else {
            self.visit_collections(database, |_, name, metadata| {
                if visible(name) {
                    emit(metadata.information(name))?;
                }
                Ok(())
            })?;
            for view in self.view_definitions(database)?.values() {
                if visible(&view.name) {
                    emit(self.view_information(database, view)?)?;
                }
            }
        }
        Ok(())
    }

    fn resolve_collection_target(
        &mut self,
        database: &str,
        target: &crate::index_catalog::Target,
    ) -> Result<Option<(String, Collection)>> {
        use crate::index_catalog::Target;
        let prefix = catalog_prefix(database)?;
        let epoch = self.database_epoch(database)?;
        let (name, metadata) = match target {
            Target::Name(name) => {
                let Some(metadata) = self.lookup_collection(database, name)? else {
                    return Ok(None);
                };
                (name.clone(), metadata)
            }
            Target::Uuid(uuid) => {
                let mut found = None;
                let mut error = None;
                self.inner.visit_read_only(
                    self.table,
                    &prefix,
                    Some(&prefix_successor(&prefix)),
                    false,
                    |key, bytes| {
                        let result = (|| {
                            let metadata = Collection::decode(bytes)?;
                            if metadata.database_epoch == epoch && metadata.uuid == *uuid {
                                let name =
                                    std::str::from_utf8(&key[prefix.len()..]).map_err(|_| {
                                        Error::new(1, "InternalError", "invalid catalog namespace")
                                    })?;
                                found = Some((name.to_owned(), metadata));
                            }
                            Ok(())
                        })();
                        if let Err(problem) = result {
                            error = Some(problem);
                        }
                        found.is_none() && error.is_none()
                    },
                )?;
                if let Some(error) = error {
                    return Err(error);
                }
                found.ok_or_else(|| {
                    Error::new(26, "NamespaceNotFound", "collection does not exist")
                })?
            }
        };
        Ok(Some((name, metadata)))
    }

    pub(crate) fn resolve_collection_name(
        &mut self,
        database: &str,
        target: &crate::index_catalog::Target,
    ) -> Result<Option<String>> {
        Ok(self
            .resolve_collection_target(database, target)?
            .map(|(name, _)| name))
    }

    pub(crate) fn list_indexes(
        &mut self,
        database: &str,
        target: &crate::index_catalog::Target,
        build_info: bool,
    ) -> Result<(String, Snapshot, bool)> {
        let logical = match target {
            crate::index_catalog::Target::Name(name) => self
                .index_bucket(database, name)?
                .map(|bucket| (name.clone(), bucket)),
            crate::index_catalog::Target::Uuid(_) => None,
        };
        let (name, metadata, series) = if let Some((name, bucket)) = logical {
            (name, bucket.metadata, Some(bucket.series))
        } else {
            let Some((name, metadata)) = self.resolve_collection_target(database, target)? else {
                let crate::index_catalog::Target::Name(name) = target else {
                    unreachable!("missing UUID targets fail during resolution")
                };
                return Err(Error::new(
                    26,
                    "NamespaceNotFound",
                    format!("ns does not exist: {database}.{name}"),
                ));
            };
            (name, metadata, None)
        };
        let root = Tree::new(&mut self.inner, self.table, metadata.identifier, true).root()?;
        if !root.is_some_and(|root| root.ready) {
            return Err(Error::new(
                1,
                "InternalError",
                "identifier index is not ready",
            ));
        }
        let mut snapshot = SnapshotWriter::new()?;
        if !metadata.idless(&name) && !metadata.options.contains_key("timeseries") {
            let spec = metadata.identifier_spec();
            snapshot.push(&if build_info {
                doc! { "spec": spec }
            } else {
                spec
            })?;
        }
        for index in &metadata.indexes {
            let root = Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, true)?
                .root()?;
            if !root.is_some_and(|root| root.ready == index.build.is_none()) {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "inconsistent secondary index readiness",
                ));
            }
            let spec = match &series {
                Some(_) if build_info => continue,
                Some(series) => {
                    let Some(spec) = series.logical_index(index.information()) else {
                        continue;
                    };
                    spec
                }
                None => index.information(),
            };
            snapshot.push(&if build_info {
                doc! {"spec": spec}
            } else {
                spec
            })?;
        }
        Ok((name, snapshot.finish()?, series.is_some()))
    }

    #[cfg(test)]
    fn collection(
        &mut self,
        database: &str,
        collection: &str,
        create: bool,
    ) -> Result<Option<[u8; 12]>> {
        Ok(self
            .metadata(database, collection, create)?
            .map(|collection| collection.id))
    }

    /// Keep primary keys out of every secondary entry. The forward mapping
    /// preserves a locator for legacy rows without changing their cursor
    /// incarnation; the reverse mapping resolves a compact index reference.
    fn record_locator(&mut self, record: &[u8], create: bool) -> Result<Option<Vec<u8>>> {
        let mut forward = record_generation_key(record)?;
        forward[0] = RECORD_LOCATOR_ID_KIND;
        let id = match self.inner.get(self.table, &forward)? {
            Some(id) => id,
            None if !create => return Ok(None),
            None => {
                let id = match self
                    .inner
                    .get(self.table, &record_generation_key(record)?)?
                {
                    Some(id) => id,
                    None => self.allocate_record_id()?.to_vec(),
                };
                if id.len() != 12 {
                    return Err(Error::new(
                        1,
                        "InternalError",
                        "invalid document incarnation",
                    ));
                }
                self.inner.put(self.table, &forward, &id)?;
                id
            }
        };
        if id.len() != 12 {
            return Err(Error::new(1, "InternalError", "invalid document locator"));
        }
        let mut locator = vec![RECORD_LOCATOR_KIND];
        locator.extend(&record[1..13]);
        locator.extend(id);
        match self.inner.get(self.table, &locator)? {
            Some(value) if value == record => (),
            None if create => self.inner.put(self.table, &locator, record)?,
            _ => {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "inconsistent document locator",
                ))
            }
        }
        Ok(Some(locator))
    }

    fn index_record(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
        document: &Document,
        record: &[u8],
        previous: Option<&Document>,
    ) -> Result<()> {
        self.insert_secondary_indexes(database, collection, metadata, document, record, previous)?;
        self.note_document_write(metadata, document)?;
        if !metadata.extended_range && metadata.options.contains_key("timeseries") {
            self.check_bucket_time(database, collection, metadata, document)?;
        }
        if metadata.capped() {
            self.write_capped(metadata, document, previous)?;
        }
        Ok(())
    }

    fn insert_secondary_indexes(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
        document: &Document,
        record: &[u8],
        previous: Option<&Document>,
    ) -> Result<()> {
        if metadata.indexes.is_empty() {
            return Ok(());
        }
        let mut locator = self.record_locator(record, true)?.expect("created locator");
        record_address::order_locator(metadata, record, document, &mut locator)?;
        for index in &metadata.indexes {
            let prepared =
                index.build.is_none() && index.spec.get_bool("prepareUnique").unwrap_or(false);
            let unique = index.build.is_none()
                && (prepared || index.spec.get_bool("unique").unwrap_or(false));
            Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                .insert_secondary_with_previous(
                    document,
                    &locator,
                    unique,
                    if prepared { previous } else { None },
                )
                .map_err(|error| error.with_duplicate_context(database, collection, &index.spec))?;
        }
        Ok(())
    }

    fn remove_secondary_indexes(
        &mut self,
        metadata: &Collection,
        document: &Document,
        record: &[u8],
    ) -> Result<()> {
        if metadata.indexes.is_empty() {
            return Ok(());
        }
        let mut locator = self.record_locator(record, false)?;
        if let Some(locator) = &mut locator {
            record_address::order_locator(metadata, record, document, locator)?;
        }
        for index in &metadata.indexes {
            let Some(locator) = &locator else {
                if index.build.is_some() {
                    continue;
                }
                return Err(Error::new(
                    1,
                    "InternalError",
                    "missing indexed document locator",
                ));
            };
            Tree::secondary(&mut self.inner, self.table, index.id, &index.spec, false)?
                .remove_secondary(document, locator, index.build.is_some())?;
        }
        Ok(())
    }

    fn erase_record(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
        document: &Document,
        record: &[u8],
    ) -> Result<()> {
        self.writable_record(database, collection, document)?;
        self.erase_record_data(metadata, document, record)?;
        self.note_document_write(metadata, document)?;
        self.journal
            .delete(database, collection, metadata, document);
        if metadata.capped() {
            self.remove_capped(metadata, document)?;
        }
        Ok(())
    }

    fn erase_record_data(
        &mut self,
        metadata: &Collection,
        document: &Document,
        record: &[u8],
    ) -> Result<()> {
        self.remove_secondary_indexes(metadata, document, record)?;
        Tree::primary(&mut self.inner, self.table, metadata, false)?.remove(document)?;
        self.erase_record_body(metadata, record)
    }

    fn erase_record_body(&mut self, metadata: &Collection, record: &[u8]) -> Result<()> {
        if let Some(locator) = self.record_locator(record, false)? {
            self.inner.delete(self.table, &locator)?;
            let mut forward = record_generation_key(record)?;
            forward[0] = RECORD_LOCATOR_ID_KIND;
            self.inner.delete(self.table, &forward)?;
        }
        self.inner.delete(self.table, record)?;
        self.inner
            .delete(self.table, &record_generation_key(record)?)?;
        self.touch_collection(&metadata.id)?;
        Ok(())
    }

    pub fn insert(
        &mut self,
        database: &str,
        collection: &str,
        document: &Document,
    ) -> Result<Bson> {
        self.insert_with_limit(database, collection, document, MAX_BSON_BYTES)
    }

    pub(crate) fn insert_prepared(
        &mut self,
        database: &str,
        collection: &str,
        prepared: &crate::insert::Prepared,
    ) -> Result<Bson> {
        // Client preparation already validated the original size. Only an _id
        // generated by that preparation can exceed the limit, by its 17 bytes.
        self.insert_with_limit(
            database,
            collection,
            prepared.document(),
            prepared.maximum_size(),
        )
    }

    fn insert_with_limit(
        &mut self,
        database: &str,
        collection: &str,
        document: &Document,
        maximum_size: usize,
    ) -> Result<Bson> {
        crate::profiler::writable(database, collection)?;
        let id = document
            .get("_id")
            .cloned()
            .unwrap_or_else(|| Bson::ObjectId(crate::object_id::on_member()));
        validate_id(&id)?;
        let mut ordered = doc! { "_id": id.clone() };
        ordered.extend(document.clone());
        let value = crate::codec::encode(&ordered)?;
        if value.len() > maximum_size {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "document exceeds 16 MiB",
            ));
        }
        let metadata = self
            .metadata(database, collection, true)?
            .expect("created collection");
        self.validate_document(database, collection, &metadata, None, &ordered)?;
        self.insert_encoded(database, collection, &metadata, &ordered, &value, None)?;
        Ok(id)
    }

    fn insert_encoded(
        &mut self,
        database: &str,
        collection: &str,
        metadata: &Collection,
        ordered: &Document,
        value: &[u8],
        append: Option<&mut identifier_index::Append>,
    ) -> Result<()> {
        self.writable_record(database, collection, ordered)?;
        let id = ordered.get("_id").expect("prepared identifier");
        let namespace = metadata.id;
        let Some((key, generation)) = self.key_for_insert(metadata, id, append.is_some())? else {
            let key = if metadata.collation().is_some() && !metadata.clustered() {
                let _scope = metadata.ordering()?.enter();
                crate::collation::comparison_value(id)?
            } else {
                id.clone()
            };
            return Err(Error::duplicate(doc! {"_id": key}).with_duplicate_context(
                database,
                collection,
                &metadata.identifier_spec(),
            ));
        };
        crate::cluster_parameters::validate_record(database, collection, ordered)?;
        if append.is_none()
            && Tree::new(&mut self.inner, self.table, metadata.identifier, false)
                .root()?
                .is_none()
        {
            let (start, upper) = scan_range(&namespace, None)?;
            if !self
                .inner
                .scan(self.table, &start, Some(&upper), 1)?
                .is_empty()
            {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "identifier index requires startup backfill",
                ));
            }
            Tree::new(&mut self.inner, self.table, metadata.identifier, false).initialize(true)?;
        }
        self.inner.insert(self.table, &key, value)?;
        self.inner
            .put(self.table, &record_generation_key(&key)?, &generation)?;
        if append.is_none() {
            Tree::primary(&mut self.inner, self.table, metadata, false)?.insert(ordered, &key)?;
        }
        self.index_record(database, collection, metadata, ordered, &key, None)?;
        if let Some(append) = append {
            append.push_record(key);
        }
        self.journal.insert(database, collection, metadata, ordered);
        self.touch_collection(&metadata.id)
    }

    pub fn get(&mut self, database: &str, collection: &str, id: &Bson) -> Result<Option<Document>> {
        Ok(self
            .get_with_record(database, collection, id)?
            .map(|(document, _)| document))
    }

    pub(crate) fn get_with_record(
        &mut self,
        database: &str,
        collection: &str,
        id: &Bson,
    ) -> Result<Option<(Document, Option<i64>)>> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(None);
        };
        self.lookup_record(&metadata, id)?
            .map(|(key, value)| {
                crate::explain::examined_document(true);
                Ok((decode_document(value)?, record_id(&key)))
            })
            .transpose()
    }

    pub fn delete(&mut self, database: &str, collection: &str, id: &Bson) -> Result<bool> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(false);
        };
        let Some((key, existing)) = self.lookup_record(&metadata, id)? else {
            return Ok(false);
        };
        self.erase_record(
            database,
            collection,
            &metadata,
            &decode_document(existing)?,
            &key,
        )?;
        Ok(true)
    }

    pub(crate) fn record_reference(&mut self, key: Vec<u8>) -> Result<RecordRef> {
        let generation = self
            .inner
            .get_read_only(self.table, &record_generation_key(&key)?)?
            .map(|value| {
                value
                    .try_into()
                    .map_err(|_| Error::new(1, "InternalError", "invalid document incarnation"))
            })
            .transpose()?;
        Ok(RecordRef { key, generation })
    }

    pub(crate) fn fetch_reference(&mut self, reference: &RecordRef) -> Result<Option<Document>> {
        if self.record_reference(reference.key.clone())?.generation != reference.generation {
            return Ok(None);
        }
        self.inner
            .get_read_only(self.table, &reference.key)?
            .map(decode_document)
            .transpose()
    }

    pub(crate) fn document_reference(
        &mut self,
        database: &str,
        collection: &str,
        document: &Document,
    ) -> Result<RecordRef> {
        let metadata = self
            .metadata(database, collection, false)?
            .expect("selected collection");
        let key =
            self.key_for_record(&metadata, document.get("_id").expect("stored identifier"))?;
        self.record_reference(key)
    }

    pub(crate) fn first_identifier_reference(
        &mut self,
        database: &str,
        collection: &str,
        bounds: &crate::index_bounds::Bounds,
        after: Option<&[u8]>,
        reverse: bool,
    ) -> Result<Option<(Vec<u8>, RecordRef)>> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(None);
        };
        let candidate = Tree::primary(&mut self.inner, self.table, &metadata, true)?
            .first_reference(bounds, after, reverse)?;
        candidate
            .map(|(key, record)| self.record_reference(record).map(|record| (key, record)))
            .transpose()
    }

    pub(crate) fn identifier_record_count(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<usize> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(0);
        };
        Tree::new(&mut self.inner, self.table, metadata.identifier, true).record_count()
    }

    /// Inline keys retain the original storage format. Larger identifiers use
    /// a digest bucket and a collision slot. Equality always compares the full
    /// canonical identifier, so digest collisions cannot merge distinct rows.
    fn locate(&mut self, metadata: &Collection, id: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        let namespace = &metadata.id;
        if id.len() <= MAX_KEY_BYTES - 13 {
            let key = document_key(namespace, id);
            let value = if self.inner.has_read_snapshot() {
                self.inner.get_read_only(self.table, &key)?
            } else {
                self.inner.get(self.table, &key)?
            };
            return Ok((key, value));
        }
        let prefix = large_identifier_prefix(namespace, id);
        let upper = prefix_successor(&prefix);
        let mut start = prefix.clone();
        let mut next_slot = 0u64;
        loop {
            let next = if self.inner.has_read_snapshot() {
                let mut next = None;
                self.inner.visit_read_only(
                    self.table,
                    &start,
                    Some(&upper),
                    false,
                    |key, value| {
                        next = Some((key.to_vec(), value.to_vec()));
                        false
                    },
                )?;
                next
            } else {
                self.inner.scan(self.table, &start, Some(&upper), 1)?.pop()
            };
            let Some((key, value)) = next else {
                break;
            };
            crate::session_cache::check_interrupt()?;
            if key.len() != prefix.len() + 8 {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "invalid identifier collision slot",
                ));
            }
            let document = decode_document(&value)?;
            let stored_id = document
                .get("_id")
                .ok_or_else(|| Error::new(1, "InternalError", "stored document has no _id"))?;
            if record_address::address(metadata, stored_id)? == id {
                return Ok((key, Some(value)));
            }
            let slot = u64::from_be_bytes(key[prefix.len()..].try_into().unwrap());
            next_slot = slot.checked_add(1).ok_or_else(|| {
                Error::new(1, "InternalError", "identifier collision slots exhausted")
            })?;
            start = exclusive_after(&key);
        }
        let mut key = prefix;
        key.extend(next_slot.to_be_bytes());
        Ok((key, None))
    }

    /// One bounded page, with an exclusive continuation key. The cursor layer
    /// owns continuation and consistency policy across separate transactions.
    pub fn scan(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Document)>> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(Vec::new());
        };
        if self.overflow_order(&metadata, after)? {
            let mut rows = Vec::new();
            if limit != 0 {
                self.visit_overflow(&metadata, after, false, |key, value| {
                    rows.push(decode_document(value).map(|doc| (key.to_vec(), doc)));
                    rows.len() < limit
                })?;
            }
            return rows.into_iter().collect();
        }
        let (start, upper) = scan_range(&metadata.id, after)?;
        self.inner
            .scan(self.table, &start, Some(&upper), limit)?
            .into_iter()
            .map(|(key, value)| Ok((key, decode_document(value)?)))
            .collect()
    }

    /// Read a cursor batch without asking STO to materialize the whole result.
    /// Fetching one raw row at a time bounds retained data to the batch plus
    /// one candidate document, even when the collection spans many MiB.
    pub fn scan_batch(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<ScanBatch> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(ScanBatch {
                rows: Vec::new(),
                has_more: false,
            });
        };
        let mut collector = BatchCollector::new(
            limit,
            crate::cursor_batch::Budget::documents(),
            stored_limit(database, collection),
            |document, _| Ok(Some(document)),
        );
        // Public storage scans also support reads after staged writes. Native
        // materialized scans merge those writes; cursor reads use the streaming path.
        if self.overflow_order(&metadata, after)? {
            let mut problem = Ok(true);
            self.visit_overflow(&metadata, after, false, |key, value| {
                problem = collector.visit(key, value);
                matches!(problem, Ok(true))
            })?;
            problem?;
            return Ok(collector.batch);
        }
        let (mut start, upper) = scan_range(&metadata.id, after)?;
        while let Some((key, value)) = self.inner.scan(self.table, &start, Some(&upper), 1)?.pop() {
            crate::session_cache::check_interrupt()?;
            start = exclusive_after(&key);
            if !collector.visit(&key, &value)? {
                break;
            }
        }
        Ok(collector.batch)
    }

    pub(crate) fn sort_documents(
        &mut self,
        database: &str,
        collection: &str,
        query: &Query,
        projection: &Projection,
        scan: Scan<'_>,
        sorter: &mut crate::sort::Sorter,
    ) -> Result<()> {
        let matched_in_branches = scan.branches.is_some();
        self.visit_records_after(database, collection, None, scan, |_, document, id| {
            if matched_in_branches || query.matches(&document)? {
                crate::explain::advanced(crate::explain::Advanced::Match);
                let document = if sorter.projection_before_sort {
                    let document = projection.apply(document, query)?;
                    crate::explain::advanced(crate::explain::Advanced::SortProject);
                    document
                } else {
                    document
                };
                sorter.push_record_id(document, projection, id)?;
            }
            Ok(true)
        })?;
        Ok(())
    }

    /// Visit from an exclusive continuation without buffering a source batch.
    /// False means the consumer stopped; no lookahead is performed after that row.
    pub(crate) fn visit_documents_after(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        scan: Scan<'_>,
        mut visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_records_after(database, collection, after, scan, |key, document, _| {
            visitor(key, document)
        })
    }

    pub(crate) fn visit_records_after(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        scan: Scan<'_>,
        mut visitor: impl FnMut(&[u8], Document, Option<i64>) -> Result<bool>,
    ) -> Result<bool> {
        if let Some(branches) = scan.branches {
            while let Some((key, document)) = branches.next(self, database, collection)? {
                if !visitor(&key, document, branches.last_record_id)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let order = scan.order;
        if let ScanOrder::Identifier(reverse) = order {
            return self.visit_identifier_skipping(
                database,
                collection,
                IdentifierScan {
                    after,
                    reverse,
                    bounds: scan.bounds,
                    branches: None,
                },
                &mut 0,
                visitor,
            );
        }
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(true);
        };
        let mut exhausted = true;
        let mut error = None;
        let limit = stored_limit(database, collection);
        self.visit_natural(&metadata, after, order.reverse(), |key, value| {
            let result = (|| {
                crate::session_cache::check_interrupt()?;
                visitor(key, scanned_document(value, limit)?, record_id(key))
            })();
            match result {
                Ok(keep_going) => {
                    exhausted = keep_going;
                    keep_going
                }
                Err(problem) => {
                    error = Some(problem);
                    false
                }
            }
        })?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok(exhausted)
    }

    pub(crate) fn scan_batch_with(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        mut request: CursorScan<'_>,
        reverse: bool,
        transform: impl FnMut(Document, Option<i64>) -> Result<Option<Document>>,
    ) -> Result<(ScanBatch, Option<BufferedRow>)> {
        if let Some(merge) = request.branches.take() {
            let mut collector = BatchCollector::new(
                request.limit,
                request.budget,
                stored_limit(database, collection),
                transform,
            );
            if let Some((key, document)) = request.pending {
                collector.append(&key, document)?;
            }
            while collector.batch.rows.len() < collector.limit {
                let Some((key, document)) = merge.next(self, database, collection)? else {
                    break;
                };
                let Some(document) = (collector.transform)(document, merge.last_record_id)? else {
                    continue;
                };
                if !collector.append(&key, document)? {
                    break;
                }
            }
            collector.batch.has_more |= collector.batch.rows.len() == collector.limit;
            return Ok((collector.batch, collector.pending));
        }
        if request.identifier {
            return self
                .scan_identifier_batch(database, collection, after, request, reverse, transform);
        }
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok((
                ScanBatch {
                    rows: Vec::new(),
                    has_more: false,
                },
                None,
            ));
        };
        let mut collector = BatchCollector::new(
            request.limit,
            request.budget,
            stored_limit(database, collection),
            transform,
        );
        let pending_key = if let Some((key, document)) = request.pending {
            collector.append(&key, document)?;
            Some(key)
        } else {
            None
        };
        let after = pending_key.as_deref().or(after);
        let mut error = None;
        self.visit_natural(&metadata, after, reverse, |key, value| {
            match collector.visit(key, value) {
                Ok(keep_going) => keep_going,
                Err(problem) => {
                    error = Some(problem);
                    false
                }
            }
        })?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok((collector.batch, collector.pending))
    }

    #[cfg(test)]
    pub(crate) fn visit_identifier_after(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        reverse: bool,
        visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_identifier_bounds(database, collection, after, reverse, None, visitor)
    }

    pub(crate) fn visit_identifier_plan(
        &mut self,
        database: &str,
        collection: &str,
        scan: IdentifierScan<'_>,
        mut visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        if let Some(merge) = scan.branches {
            while let Some((key, document)) = merge.next(self, database, collection)? {
                if !visitor(&key, document)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        self.visit_identifier_bounds(
            database,
            collection,
            scan.after,
            scan.reverse,
            scan.bounds,
            visitor,
        )
    }

    pub(crate) fn visit_identifier_bounds(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        reverse: bool,
        bounds: Option<&crate::index_bounds::Bounds>,
        mut visitor: impl FnMut(&[u8], Document) -> Result<bool>,
    ) -> Result<bool> {
        self.visit_identifier_skipping(
            database,
            collection,
            IdentifierScan {
                after,
                reverse,
                bounds,
                branches: None,
            },
            &mut 0,
            |key, document, _| visitor(key, document),
        )
    }

    fn visit_identifier_skipping(
        &mut self,
        database: &str,
        collection: &str,
        scan: IdentifierScan<'_>,
        skip: &mut usize,
        visitor: impl FnMut(&[u8], Document, Option<i64>) -> Result<bool>,
    ) -> Result<bool> {
        let Some(metadata) = self.metadata(database, collection, false)? else {
            return Ok(true);
        };
        let mut tree = Tree::primary(&mut self.inner, self.table, &metadata, true)?;
        let all = crate::index_bounds::Bounds::all();
        tree.visit_bounds_skipping(
            scan.bounds.unwrap_or(&all),
            scan.after,
            scan.reverse,
            skip,
            visitor,
        )
    }

    pub(crate) fn scan_identifier_batch(
        &mut self,
        database: &str,
        collection: &str,
        after: Option<&[u8]>,
        request: CursorScan<'_>,
        reverse: bool,
        transform: impl FnMut(Document, Option<i64>) -> Result<Option<Document>>,
    ) -> Result<(ScanBatch, Option<BufferedRow>)> {
        let after = request
            .pending
            .as_ref()
            .map(|(key, _)| key.clone())
            .or_else(|| after.map(<[u8]>::to_vec));
        let mut collector = BatchCollector::new(
            request.limit,
            request.budget,
            stored_limit(database, collection),
            transform,
        );
        if let Some((key, document)) = request.pending {
            collector.append(&key, document)?;
        }
        if collector.batch.rows.len() < collector.limit {
            let mut skip = request.index_skip;
            self.visit_identifier_skipping(
                database,
                collection,
                IdentifierScan {
                    after: after.as_deref(),
                    reverse,
                    bounds: request.bounds.as_deref(),
                    branches: None,
                },
                &mut skip,
                |key, document, id| {
                    let Some(document) = (collector.transform)(document, id)? else {
                        return Ok(true);
                    };
                    if !collector.append(key, document)? {
                        return Ok(false);
                    }
                    Ok(collector.batch.rows.len() < collector.limit)
                },
            )?;
        }
        collector.batch.has_more |= collector.batch.rows.len() == collector.limit;
        Ok((collector.batch, collector.pending))
    }

    #[cfg(test)]
    pub(crate) fn update_next(
        &mut self,
        database: &str,
        collection: &str,
        continuation: Option<&([u8; 12], Vec<u8>)>,
        query: &Query,
        update: &Update,
        upsert: bool,
    ) -> Result<Option<UpdateStep>> {
        let metadata = self.metadata(database, collection, false)?;
        if let Some((generation, _)) = continuation {
            if metadata.as_ref().map(|metadata| metadata.generation) != Some(*generation) {
                return Err(Error::new(
                    175,
                    "QueryPlanKilled",
                    "collection was dropped or renamed during update",
                ));
            }
        }
        let mut candidate = None;
        if let Some(metadata) = &metadata {
            if let Some(id) = query.point_id() {
                if continuation.is_none() {
                    candidate = self.lookup_record(metadata, id)?;
                }
            } else {
                let (start, upper) =
                    scan_range(&metadata.id, continuation.map(|(_, key)| key.as_slice()))?;
                let mut scan_error = None;
                self.inner.visit_read_only(
                    self.table,
                    &start,
                    Some(&upper),
                    false,
                    |key, value| match crate::codec::decode(value)
                        .and_then(|document| query.matches(&document))
                    {
                        Ok(true) => {
                            candidate = Some((key.to_vec(), value.to_vec()));
                            false
                        }
                        Ok(false) => true,
                        Err(error) => {
                            scan_error = Some(error);
                            false
                        }
                    },
                )?;
                if let Some(error) = scan_error {
                    return Err(error);
                }
            }
        }
        if let Some((key, previous)) = candidate {
            let old = decode_document(&previous)?;
            self.writable_record(database, collection, &old)?;
            let new = update.apply(&old, query, false, upsert, &self.clock)?;
            let encoded = crate::codec::encode(&new.document)?;
            let modified = new.modified;
            if modified {
                let metadata = metadata.as_ref().expect("matched collection");
                self.validate_document(database, collection, metadata, Some(&old), &new.document)?;
                self.remove_secondary_indexes(metadata, &old, &key)?;
                self.inner.put(self.table, &key, &encoded)?;
                self.index_record(
                    database,
                    collection,
                    metadata,
                    &new.document,
                    &key,
                    Some(&old),
                )?;
                self.journal
                    .update(database, collection, metadata, &old, &new)?;
                self.touch_collection(&metadata.id)?;
            }
            return Ok(Some(UpdateStep {
                continuation: Some((metadata.unwrap().generation, key)),
                modified,
                inserted: None,
            }));
        }
        if upsert {
            let seed = update.seed(query)?;
            let document = update.apply(&seed, query, true, true, &self.clock)?;
            let id = self.insert(database, collection, &document.document)?;
            return Ok(Some(UpdateStep {
                continuation: None,
                modified: false,
                inserted: Some(id),
            }));
        }
        Ok(None)
    }
}

fn record_generation_key(record: &[u8]) -> Result<Vec<u8>> {
    if record.len() < 13 || record[0] != 1 {
        return Err(Error::new(
            1,
            "InternalError",
            "invalid document record key",
        ));
    }
    let mut key = record.to_vec();
    key[0] = RECORD_GENERATION_KIND;
    Ok(key)
}

fn scan_range(namespace: &[u8; 12], after: Option<&[u8]>) -> Result<(Vec<u8>, Vec<u8>)> {
    scan_direction_range(namespace, after, false)
}

fn scan_direction_range(
    namespace: &[u8; 12],
    after: Option<&[u8]>,
    reverse: bool,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let prefix = document_key(namespace, &[]);
    let upper = prefix_successor(&prefix);
    match after {
        Some(key) if key.starts_with(&prefix) => {
            if reverse {
                Ok((prefix, key.to_vec()))
            } else {
                Ok((exclusive_after(key), upper))
            }
        }
        Some(_) => Err(Error::bad_value(
            "cursor continuation belongs to another collection",
        )),
        None => Ok((prefix, upper)),
    }
}

pub(crate) fn prefix_successor(prefix: &[u8]) -> Vec<u8> {
    let mut upper = prefix.to_vec();
    // All record keys start with a kind byte below 255, so a successor exists.
    while upper.last() == Some(&255) {
        upper.pop();
    }
    *upper.last_mut().unwrap() += 1;
    upper
}

fn exclusive_after(key: &[u8]) -> Vec<u8> {
    if key.len() == MAX_KEY_BYTES {
        // A longer extension could not be a legal storage key. Advancing to
        // the next prefix avoids exceeding STO's key bound during pagination.
        prefix_successor(key)
    } else {
        let mut next = key.to_vec();
        next.push(0);
        next
    }
}

const OVERFLOW_TAG: &[u8] = &[0, 0, 0, 0, 255];
fn large_identifier_prefix(namespace: &[u8; 12], id: &[u8]) -> Vec<u8> {
    // Equality encodings reserve this tag; it cannot be an inline identifier.
    let mut key = document_key(namespace, OVERFLOW_TAG);
    key.extend(Sha256::digest(id));
    key
}

fn catalog_key(database: &str, collection: &str) -> Result<Vec<u8>> {
    validate_database(database)?;
    if collection.is_empty()
        || collection.contains('\0')
        || collection.contains('$')
        || database.len() + collection.len() + 1 > 255
    {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "invalid collection name",
        ));
    }
    let mut key = catalog_prefix(database)?;
    key.extend(collection.as_bytes());
    Ok(key)
}

fn validate_database(database: &str) -> Result<()> {
    if database.is_empty()
        || database.len() > 63
        || database.chars().any(|c| " /\\.\"$\0".contains(c))
    {
        return Err(Error::new(73, "InvalidNamespace", "invalid database name"));
    }
    Ok(())
}

fn database_key(database: &str) -> Result<Vec<u8>> {
    validate_database(database)?;
    let mut key = vec![3];
    key.extend(database.as_bytes());
    Ok(key)
}

fn catalog_prefix(database: &str) -> Result<Vec<u8>> {
    validate_database(database)?;
    let mut key = vec![0];
    key.extend(database.as_bytes());
    key.push(0);
    Ok(key)
}

fn document_key(namespace: &[u8; 12], id: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(13 + id.len());
    key.push(1);
    key.extend(namespace);
    key.extend(id);
    key
}

fn decode_document(value: impl AsRef<[u8]>) -> Result<Document> {
    crate::codec::decode(value.as_ref())
        .map_err(|error| Error::new(1, "InternalError", format!("invalid stored BSON: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    include!("storage/partial_tests.rs");

    #[test]
    fn document_generations_stay_inside_dbpath_and_never_hide_legacy_rows() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        drop(Store::open(&data).unwrap());
        assert!(data.join("documents/CURRENT").is_file());
        assert!(data.join("documents.mako/CURRENT").is_file());
        assert!(!root.path().join("data.mako").exists());
        drop(Store::open(&data).unwrap());

        let old = root.path().join("legacy");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("CURRENT"), "MANIFEST-000001\n").unwrap();
        assert!(Store::open(&old).is_err());
        assert!(!old.join("documents.mako").exists());
    }

    #[test]
    fn encoded_counts_deduplicate_without_fetching_and_require_ready_indexes() {
        use crate::index_bounds::Bounds;
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let document = doc! {"_id": 1, "a": [1, 2, 1]};
        store
            .transaction(&mut worker, |tx| tx.insert("count", "rows", &document))
            .unwrap();
        let definition =
            crate::index_spec::normalize(&doc! {"key": {"a": 1}, "name": "candidate"}).unwrap();
        store
            .create_indexes(&mut worker, "count", "rows", &[definition])
            .unwrap();
        let (index, record) = store
            .transaction(&mut worker, |tx| {
                let index = tx
                    .resolve_secondary_hint(
                        "count",
                        "rows",
                        &Bson::String("candidate".into()),
                        false,
                    )?
                    .unwrap();
                let metadata = tx.metadata("count", "rows", false)?.unwrap();
                let key = tx.key_for_record(&metadata, &1.into())?;
                tx.inner.put(tx.table, &key, b"unreadable BSON")?;
                Ok((index, key))
            })
            .unwrap();
        let bounds =
            crate::secondary_bounds::Plan::new(&index, &Query::parse(&Document::new()).unwrap())
                .unwrap()
                .scan;
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.count_index_bounds("count", "rows", None, &Bounds::all(), 0, None)?,
                    1
                );
                assert_eq!(
                    tx.count_index_bounds("count", "rows", Some(&index), &bounds, 0, None)?,
                    1
                );
                assert_eq!(
                    tx.count_index_bounds("count", "rows", Some(&index), &bounds, 1, None)?,
                    0
                );
                assert!(tx.get("count", "rows", &Bson::Int32(1)).is_err());
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.inner
                    .put(tx.table, &record, &crate::codec::encode(&document)?)?;
                let mut tree =
                    Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?;
                let mut root = tree.root()?.unwrap();
                root.ready = false;
                tree.save_root(&root)
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.count_index_bounds(
                    "count",
                    "rows",
                    Some(&index),
                    &bounds,
                    0,
                    None
                ))
                .unwrap_err()
                .code,
            1
        );
        store
            .transaction(&mut worker, |tx| {
                let mut tree =
                    Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?;
                let mut root = tree.root()?.unwrap();
                root.ready = true;
                tree.save_root(&root)
            })
            .unwrap();
        let position = store.database.applied().unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            assert!(tx.delete("count", "rows", &Bson::Int32(1))?);
            Err(Error::bad_value("abort count test deletion"))
        });
        assert_eq!(aborted.unwrap_err().code, 2);
        assert_eq!(store.database.applied().unwrap(), position);
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.count_index_bounds(
                    "count",
                    "rows",
                    Some(&index),
                    &bounds,
                    0,
                    None
                ))
                .unwrap(),
            1
        );
        store
            .transaction(&mut worker, |tx| {
                tx.delete("count", "rows", &Bson::Int32(1))
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.count_index_bounds(
                    "count",
                    "rows",
                    Some(&index),
                    &bounds,
                    0,
                    None
                ))
                .unwrap(),
            0
        );
        store
            .transaction(&mut worker, |tx| {
                tx.insert("count", "rows", &doc! {"_id": 2, "a": [1, 2, 3]})
            })
            .unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.count_index_bounds(
                    "count",
                    "rows",
                    Some(&index),
                    &bounds,
                    0,
                    Some(1)
                ))
                .unwrap(),
            1
        );
    }

    #[test]
    fn deep_secondary_keys_build_and_reopen_before_read_depth_validation() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let directory = tempfile::tempdir().unwrap();
                let mut value = Bson::Int32(1);
                for _ in 0..100 {
                    value = Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                        code: "x".into(),
                        scope: doc! { "x": value },
                    });
                }
                let document = doc! { "_id": 1, "p": 1, "v": value };
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                store
                    .transaction(&mut worker, |tx| tx.insert("depth", "rows", &document))
                    .unwrap();
                let patterns = [
                    doc! { "v": 1 },
                    doc! { "v": -1 },
                    doc! { "p": 1, "v": -1 },
                    doc! { "v": 1, "p": -1 },
                ];
                for (position, key) in patterns.into_iter().enumerate() {
                    let definition = crate::index_spec::normalize(&doc! {
                        "key": key, "name": format!("deep{position}"), "unique": true
                    })
                    .unwrap();
                    store
                        .create_indexes(&mut worker, "depth", "rows", &[definition])
                        .unwrap();
                }
                drop(worker);
                drop(store);
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                assert_eq!(
                    store
                        .transaction(&mut worker, |tx| tx.get("depth", "rows", &1.into()))
                        .unwrap(),
                    Some(document.clone())
                );
                for position in 0..4 {
                    let name = format!("deep{position}");
                    for reverse in [false, true] {
                        let error = store
                            .transaction(&mut worker, |tx| {
                                secondary_documents(tx, "depth", "rows", &name, reverse)
                            })
                            .unwrap_err();
                        assert_eq!(error.code, 15);
                    }
                }
                // Index maintenance uses encoded comparisons; an unreadable
                // BSON key must not prevent removal or a subsequent insert.
                store
                    .transaction(&mut worker, |tx| {
                        assert!(tx.delete("depth", "rows", &1.into())?);
                        tx.insert("depth", "rows", &document)?;
                        Ok(())
                    })
                    .unwrap();
                let failed: Result<()> = store.transaction(&mut worker, |tx| {
                    assert!(tx.delete("depth", "rows", &1.into())?);
                    Err(Error::bad_value("abort deep-key removal"))
                });
                assert!(failed.is_err());
                assert_eq!(
                    store
                        .transaction(&mut worker, |tx| tx.get("depth", "rows", &1.into()))
                        .unwrap(),
                    Some(document)
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_identifier_numeric_aliases_survive_reopen_without_reference_crashes() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let nested = |kind, mut value| {
                    let levels = match kind {
                        0 => 179,
                        1 => 178,
                        _ => 100,
                    };
                    for _ in 0..levels {
                        value = match kind {
                            0 => Bson::Document(doc! { "x": value }),
                            1 => Bson::Array(vec![value]),
                            _ => Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                                code: "x".into(),
                                scope: doc! { "x": value },
                            }),
                        };
                    }
                    if kind == 1 {
                        Bson::Document(doc! { "a": value })
                    } else {
                        value
                    }
                };
                let directory = tempfile::tempdir().unwrap();
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                for kind in 0..3 {
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert(
                                "depth",
                                "rows",
                                &doc! {
                                    "_id": nested(kind, Bson::Int32(1)), "kind": kind
                                },
                            )
                        })
                        .unwrap();
                }
                drop(worker);
                drop(store);
                let store = Store::open(directory.path()).unwrap();
                let mut worker = store.attach_worker().unwrap();
                for kind in 0..3 {
                    let alias = nested(kind, Bson::Int64(1));
                    let found = store
                        .transaction(&mut worker, |tx| tx.get("depth", "rows", &alias))
                        .unwrap()
                        .unwrap();
                    assert_eq!(found.get("_id"), Some(&nested(kind, Bson::Int32(1))));
                    let error = store
                        .transaction(&mut worker, |tx| {
                            tx.insert("depth", "rows", &doc! { "_id": &alias })
                        })
                        .unwrap_err();
                    assert_eq!(error.code, 11000);
                }
                assert_eq!(
                    store
                        .transaction(&mut worker, |tx| { tx.scan("depth", "rows", None, 10) })
                        .unwrap()
                        .len(),
                    3
                );
                let indexed = store
                    .transaction(&mut worker, |tx| {
                        tx.visit_identifier_after("depth", "rows", None, false, |_, _| Ok(true))
                    })
                    .unwrap_err();
                assert_eq!(indexed.code, 15);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn generated_identifier_size_allowance_rolls_back_and_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let mut source = doc! { "value": 1, "payload": "" };
        let overhead = crate::codec::encode(&source).unwrap().len();
        source.insert("payload", "p".repeat(MAX_BSON_BYTES - overhead));
        let store = Store::open(directory.path()).unwrap();
        let prepared = store.prepare_insert(&source, false).unwrap();
        let id = prepared.document().get("_id").unwrap().clone();
        let mut worker = store.attach_worker().unwrap();
        let failed: Result<()> = store.transaction(&mut worker, |tx| {
            tx.insert_prepared("growth", "rows", &prepared)?;
            Err(Error::bad_value("abort prepared insert"))
        });
        assert!(failed.is_err());
        assert!(store
            .transaction(&mut worker, |tx| tx.get("growth", "rows", &id))
            .unwrap()
            .is_none());
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert(
                    "growth",
                    "rows",
                    prepared.document()
                ))
                .unwrap_err()
                .code,
            10334
        );
        store
            .transaction(&mut worker, |tx| {
                tx.insert_prepared("growth", "rows", &prepared)
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let document = store
            .transaction(&mut worker, |tx| tx.get("growth", "rows", &id))
            .unwrap()
            .unwrap();
        assert_eq!(&document, prepared.document());
        assert_eq!(
            crate::codec::encode(&document).unwrap().len(),
            crate::insert::MAX_STORED_BYTES
        );
        let query = Query::parse(&doc! { "_id": id }).unwrap();
        let update =
            Update::parse(&Bson::Document(doc! { "$set": { "value": 2 } }), false, &[]).unwrap();
        assert!(
            store
                .transaction(&mut worker, |tx| tx
                    .update_next("growth", "rows", None, &query, &update, false))
                .unwrap()
                .unwrap()
                .modified
        );
        let grown =
            Update::parse(&Bson::Document(doc! { "$set": { "extra": 1 } }), false, &[]).unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx
                    .update_next("growth", "rows", None, &query, &grown, false))
                .err()
                .unwrap()
                .code,
            10334
        );
    }

    fn install_secondary(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        spec: Document,
    ) -> Result<[u8; 12]> {
        let mut metadata = tx.metadata(database, collection, true)?.unwrap();
        let index = crate::catalog::Index {
            id: ObjectId::new().bytes(),
            spec: crate::index_spec::normalize(&spec)?,
            information: None,
            build: None,
        };
        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?.initialize(true)?;
        let (mut start, upper) = scan_range(&metadata.id, None)?;
        while let Some((key, bytes)) = tx.inner.scan(tx.table, &start, Some(&upper), 1)?.pop() {
            let locator = tx.record_locator(&key, true)?.unwrap();
            Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?
                .insert_secondary(
                    &decode_document(bytes)?,
                    &locator,
                    index.spec.get_bool("unique").unwrap_or(false),
                )?;
            start = exclusive_after(&key);
        }
        let id = index.id;
        metadata.indexes.push(index);
        tx.inner.put(
            tx.table,
            &catalog_key(database, collection)?,
            &metadata.encode()?,
        )?;
        Ok(id)
    }

    fn secondary_documents(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        name: &str,
        reverse: bool,
    ) -> Result<Vec<Document>> {
        let metadata = tx.metadata(database, collection, false)?.unwrap();
        let index = metadata
            .indexes
            .iter()
            .find(|index| index.spec.get_str("name") == Ok(name))
            .unwrap();
        let mut documents = Vec::new();
        Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?.visit(
            None,
            reverse,
            |_, document| {
                documents.push(document);
                Ok(true)
            },
        )?;
        Ok(documents)
    }

    #[test]
    fn secondary_indexes_maintain_writes_and_rollback_across_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                install_secondary(
                    tx,
                    "secondary",
                    "rows",
                    doc! {"key":{"a":1,"b":-1},"name":"compound"},
                )?;
                install_secondary(
                    tx,
                    "secondary",
                    "rows",
                    doc! {"key":{"u":-1},"name":"unique","unique":true,"sparse":true},
                )?;
                install_secondary(
                    tx,
                    "secondary",
                    "rows",
                    doc! {"key":{"items.x":1,"items.y":-1},"name":"arrays"},
                )?;
                Ok(())
            })
            .unwrap();
        for id in 0..64 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert(
                        "secondary",
                        "rows",
                        &doc! {
                            "_id":id,"a":id%5,"b":id%7,"u":id,
                            "items":[{"x":id,"y":0},{"x":id+1,"y":1},{"x":id,"y":0}]
                        },
                    )
                })
                .unwrap();
        }
        let original = store
            .transaction(&mut worker, |tx| {
                let compound = secondary_documents(tx, "secondary", "rows", "compound", false)?;
                let mut expected: Vec<_> = (0..64).collect();
                expected.sort_by_key(|id| (id % 5, -(id % 7), *id));
                assert_eq!(
                    compound
                        .iter()
                        .map(|row| row.get_i32("_id").unwrap())
                        .collect::<Vec<_>>(),
                    expected
                );
                let metadata = tx.metadata("secondary", "rows", false)?.unwrap();
                let index = &metadata.indexes[0];
                for reverse in [false, true] {
                    let mut after = None;
                    let mut paged = Vec::new();
                    loop {
                        let mut next = after.clone();
                        let mut count = 0;
                        let exhausted =
                            Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?
                                .visit(after.as_deref(), reverse, |key, document| {
                                    paged.push(document.get_i32("_id").unwrap());
                                    next = Some(key.to_vec());
                                    count += 1;
                                    Ok(count < 3)
                                })?;
                        after = next;
                        if exhausted {
                            break;
                        }
                    }
                    let mut order = expected.clone();
                    if reverse {
                        order.reverse();
                    }
                    assert_eq!(paged, order);
                }
                let descending = secondary_documents(tx, "secondary", "rows", "unique", false)?;
                assert_eq!(
                    descending
                        .iter()
                        .map(|row| row.get_i32("u").unwrap())
                        .collect::<Vec<_>>(),
                    (0..64).rev().collect::<Vec<_>>()
                );
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "arrays", false)?.len(),
                    128
                );
                Ok(compound)
            })
            .unwrap();
        for document in [
            doc! {"_id":100,"a":-999,"u":1},
            doc! {"_id":100,"a":[1,2],"b":[3,4],"u":100},
        ] {
            let expected = if document.get("a").unwrap().as_array().is_some() {
                171
            } else {
                11000
            };
            let error = store
                .transaction(&mut worker, |tx| tx.insert("secondary", "rows", &document))
                .unwrap_err();
            assert_eq!(error.code, expected);
        }
        let failed_update =
            Update::parse(&Bson::Document(doc! {"$set":{"a":-99,"u":1}}), false, &[]).unwrap();
        let query = Query::parse(&doc! {"_id":2}).unwrap();
        let error = store
            .transaction(&mut worker, |tx| {
                tx.update_next("secondary", "rows", None, &query, &failed_update, false)
            })
            .err()
            .unwrap();
        assert_eq!(error.code, 11000);
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.delete("secondary", "rows", &Bson::Int32(0))?;
            tx.insert("secondary", "rows", &doc! {"_id":100,"u":100})?;
            Err(Error::bad_value("abort staged secondary changes"))
        });
        assert!(aborted.is_err());
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "compound", false)?,
                    original
                );
                assert!(tx.get("secondary", "rows", &Bson::Int32(100))?.is_none());
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "arrays", false)?.len(),
                    128
                );
                Ok(())
            })
            .unwrap();
        // Exercise replacement, modifier update, upsert, point delete and scan delete.
        for update in [
            doc! {"a":-2,"b":8,"u":200,"items":[{"x":-1,"y":2}]},
            doc! {"$set":{"a":-3,"items":[{"x":-2,"y":1},{"x":-2,"y":1}]}},
        ] {
            let update = Update::parse(&Bson::Document(update), false, &[]).unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.update_next("secondary", "rows", None, &query, &update, false)
                })
                .unwrap();
        }
        store
            .transaction(&mut worker, |tx| {
                let upsert = Update::parse(&Bson::Document(doc! {"$set":{"a":-10}}), false, &[])?;
                tx.update_next(
                    "secondary",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":70})?,
                    &upsert,
                    true,
                )?;
                tx.insert("secondary", "rows", &doc! {"_id":71,"a":-11})?;
                let generation = tx.collection_generation("secondary", "rows")?;
                tx.delete_next(
                    "secondary",
                    "rows",
                    generation,
                    None,
                    &Query::parse(&doc! {"_id":0})?,
                )?;
                Ok(())
            })
            .unwrap();
        for id in (3..64).step_by(3) {
            store
                .transaction(&mut worker, |tx| {
                    tx.delete("secondary", "rows", &Bson::Int32(id))
                })
                .unwrap();
        }
        let snapshot = store
            .transaction(&mut worker, |tx| {
                let generation = tx.collection_generation("secondary", "rows")?;
                let deleted = tx.delete_batch(
                    "secondary",
                    "rows",
                    generation,
                    None,
                    &Query::parse(&doc! {"a":4})?,
                )?;
                assert!(deleted.count > 0);
                let compound = secondary_documents(tx, "secondary", "rows", "compound", false)?;
                assert!(!compound.iter().any(|row| row.get_i32("a") == Ok(4)));
                let unique = secondary_documents(tx, "secondary", "rows", "unique", false)?;
                assert_eq!(unique.len() + 2, compound.len());
                let arrays = secondary_documents(tx, "secondary", "rows", "arrays", false)?;
                assert_eq!(arrays.len(), 2 * compound.len() - 3);
                assert_eq!(compound[0].get_i32("_id"), Ok(71));
                Ok((compound, unique, arrays))
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "compound", false)?,
                    snapshot.0
                );
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "unique", true)?,
                    snapshot.1.iter().rev().cloned().collect::<Vec<_>>()
                );
                assert_eq!(
                    secondary_documents(tx, "secondary", "rows", "arrays", false)?,
                    snapshot.2
                );
                tx.rename_collection(("secondary", "rows"), ("renamed", "rows"), false)?;
                assert_eq!(
                    secondary_documents(tx, "renamed", "rows", "compound", false)?,
                    snapshot.0
                );
                tx.drop_database("renamed")?;
                Ok(())
            })
            .unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                for kind in [0, 1, 2, 4, 5, 6, 7, 8, 9] {
                    assert!(
                        tx.inner
                            .scan(tx.table, &[kind], Some(&[kind + 1]), 1)?
                            .is_empty(),
                        "kind {kind}"
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn raw_field_names_and_secondary_catalog_survive_reopen_and_updates() {
        let directory = tempfile::tempdir().unwrap();
        let names: [bson::FieldName; 3] = [vec![0xff].into(), vec![0x80].into(), "\u{fffd}".into()];
        let specs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| doc! {"key": {name.clone(): 1}, "name": format!("raw_{i}")})
            .collect();
        let mut documents = [doc! {"_id": 0}, doc! {"_id": 1}];
        for (i, name) in names.iter().enumerate() {
            documents[0].insert(name.clone(), [3, 1, 2][i]);
            documents[1].insert(name.clone(), [1, 2, 3][i]);
        }
        for pass in 0..3 {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    if pass == 0 {
                        for document in &documents {
                            tx.insert("raw_names", "rows", document)?;
                        }
                        for spec in &specs {
                            install_secondary(tx, "raw_names", "rows", spec.clone())?;
                        }
                    }
                    let metadata = tx.metadata("raw_names", "rows", false)?.unwrap();
                    assert_eq!(metadata.indexes.len(), specs.len());
                    for (index, spec) in metadata.indexes.iter().zip(&specs) {
                        assert_eq!(index.spec.get_document("key"), spec.get_document("key"));
                    }
                    for document in &documents {
                        let stored = tx
                            .get("raw_names", "rows", document.get("_id").unwrap())?
                            .unwrap();
                        assert_eq!(
                            crate::codec::encode(&stored)?,
                            crate::codec::encode(document)?
                        );
                    }
                    for (i, spec) in specs.iter().enumerate() {
                        let mut expected = documents.to_vec();
                        expected.sort_by_key(|row| row.get_i32(&names[i]).unwrap());
                        assert_eq!(
                            secondary_documents(
                                tx,
                                "raw_names",
                                "rows",
                                spec.get_str("name").unwrap(),
                                false,
                            )?,
                            expected
                        );
                    }
                    if pass == 1 {
                        let update = Update::parse(
                            &doc! {"$set": {names[0].clone(): 0}}.into(),
                            false,
                            &[],
                        )?;
                        tx.update_next(
                            "raw_names",
                            "rows",
                            None,
                            &Query::parse(&doc! {"_id": 0})?,
                            &update,
                            false,
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
            if pass == 1 {
                documents[0].insert(names[0].clone(), 0);
            }
        }
    }

    #[test]
    fn secondary_unique_indexes_serialize_competing_writers() {
        use std::sync::Barrier;
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                install_secondary(
                    tx,
                    "unique",
                    "rows",
                    doc! {"key":{"a":1},"name":"a","unique":true},
                )?;
                Ok(())
            })
            .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|id| {
                let store = Arc::clone(&store);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut worker = store.attach_worker().unwrap();
                    barrier.wait();
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert("unique", "rows", &doc! {"_id":id,"a":[1,1,2]})
                        })
                        .map(|_| 0)
                        .unwrap_or_else(|error| error.code)
                })
            })
            .collect();
        let mut outcomes: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        outcomes.sort();
        assert_eq!(outcomes, vec![0, 11000]);
        store
            .transaction(&mut worker, |tx| {
                let rows = secondary_documents(tx, "unique", "rows", "a", false)?;
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0], rows[1]);
                assert_eq!(tx.scan_batch("unique", "rows", None, 10)?.rows.len(), 1);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn secondary_locators_preserve_legacy_incarnations_and_catalog_snapshots() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let record = store
            .transaction(&mut worker, |tx| {
                let mut metadata = tx.metadata("legacy", "rows", true)?.unwrap();
                metadata.sequence_keys = false;
                tx.inner.put(
                    tx.table,
                    &catalog_key("legacy", "rows")?,
                    &metadata.encode()?,
                )?;
                tx.insert("legacy", "rows", &doc! {"_id":1,"a":2})?;
                let record = tx.key_for_record(&metadata, &1.into())?;
                tx.inner
                    .delete(tx.table, &record_generation_key(&record)?)?;
                Ok(record)
            })
            .unwrap();
        let reference = store
            .transaction(&mut worker, |tx| tx.record_reference(record.clone()))
            .unwrap();
        assert_eq!(reference.generation, None);
        store
            .transaction(&mut worker, |tx| {
                install_secondary(tx, "legacy", "rows", doc! {"key":{"a":1},"name":"a"})?;
                Ok(())
            })
            .unwrap();
        let locator = store
            .transaction(&mut worker, |tx| {
                assert_eq!(tx.record_reference(record.clone())?, reference);
                assert_eq!(tx.fetch_reference(&reference)?.unwrap().get_i32("a"), Ok(2));
                let (_, mut snapshot, _) = tx.list_indexes(
                    "legacy",
                    &crate::index_catalog::Target::Name("rows".into()),
                    false,
                )?;
                assert_eq!(snapshot.page(100)?.0.len(), 2);
                let locator = tx.record_locator(&record, false)?.unwrap();
                assert_eq!(locator.len(), 25);
                Ok(locator)
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.delete("legacy", "rows", &Bson::Int32(1))?;
                assert!(tx.inner.get(tx.table, &locator)?.is_none());
                tx.insert("legacy", "rows", &doc! {"_id":1,"a":3})?;
                assert_ne!(tx.record_locator(&record, false)?.unwrap(), locator);
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.fetch_reference(&reference)?.is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn secondary_entries_do_not_duplicate_large_primary_keys() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let id = Bson::String("x".repeat(900 * 1024));
        store
            .transaction(&mut worker, |tx| {
                for number in 0..63 {
                    let field = format!("f{number}");
                    install_secondary(
                        tx,
                        "compact",
                        "rows",
                        doc! {"key":{field:1},"name":format!("index{number}")},
                    )?;
                }
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("compact", "rows", &doc! {"_id":id.clone()})?;
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("compact", "rows", false)?.unwrap();
                for index in &metadata.indexes {
                    let prefix = identifier_index::prefix(identifier_index::ENTRY_KIND, &index.id);
                    let entries =
                        tx.inner
                            .scan(tx.table, &prefix, Some(&prefix_successor(&prefix)), 2)?;
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].0.len(), 25);
                    assert!(entries[0].1.len() < 100);
                }
                let update = Update::parse(&Bson::Document(doc! {"$set":{"f3":2}}), false, &[])?;
                tx.update_next(
                    "compact",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":id.clone()})?,
                    &update,
                    false,
                )?;
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.delete("compact", "rows", &id)?);
                for kind in [6, 7, 8, 9] {
                    assert!(tx
                        .inner
                        .scan(tx.table, &[kind], Some(&[kind + 1]), 1)?
                        .is_empty());
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn secondary_long_compound_keys_use_bounded_entries_and_recompute_after_updates() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let identity = store
            .transaction(&mut worker, |tx| {
                install_secondary(
                    tx,
                    "long",
                    "rows",
                    doc! {"key":{"a":1,"a.payload":-1},"name":"long","unique":true},
                )
            })
            .unwrap();
        let base = "\0".repeat(MAX_BSON_BYTES - 1024);
        for id in 0..3 {
            let value = format!("{base}{id}");
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("long", "rows", &doc! {"_id":id,"a":{"payload":value}})
                })
                .unwrap();
        }
        let duplicate = store
            .transaction(&mut worker, |tx| {
                tx.insert(
                    "long",
                    "rows",
                    &doc! {"_id":99,"a":{"payload":format!("{base}1")}},
                )
            })
            .unwrap_err();
        assert_eq!(duplicate.code, 11000);
        let update = Update::parse(
            &Bson::Document(doc! {"$set":{"a.payload":format!("{base}4")}}),
            false,
            &[],
        )
        .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.update_next(
                    "long",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id":1})?,
                    &update,
                    false,
                )?;
                tx.delete("long", "rows", &Bson::Int32(2))?;
                let prefix = identifier_index::prefix(identifier_index::ENTRY_KIND, &identity);
                let entries =
                    tx.inner
                        .scan(tx.table, &prefix, Some(&prefix_successor(&prefix)), 10)?;
                assert_eq!(entries.len(), 2);
                assert!(entries
                    .iter()
                    .all(|(key, value)| key.len() == 25 && value.len() <= 8192 + 34));
                let rows = secondary_documents(tx, "long", "rows", "long", false)?;
                assert_eq!(
                    rows.iter()
                        .map(|row| row.get_i32("_id").unwrap())
                        .collect::<Vec<_>>(),
                    vec![0, 1]
                );
                Ok(())
            })
            .unwrap();
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let rows = secondary_documents(tx, "long", "rows", "long", true)?;
                assert_eq!(
                    rows.iter()
                        .map(|row| row.get_i32("_id").unwrap())
                        .collect::<Vec<_>>(),
                    vec![1, 0]
                );
                assert!(tx.get("long", "rows", &Bson::Int32(99))?.is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn cache_clear_deadline_expires_while_waiting_for_the_gate_without_clearing_plans() {
        use crate::document::{Context, Engine};
        use crate::plan_cache::{Key, Plan};
        use std::sync::mpsc;
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let namespace = store
            .transaction(&mut worker, |tx| {
                tx.create_collection("deadline_cache", "rows")?;
                Ok(tx.plan_cache_namespace("deadline_cache", "rows")?.unwrap())
            })
            .unwrap();
        drop(worker);
        let key = Key::new(&Query::parse(&doc! {}).unwrap(), vec![], None, false).unwrap();
        for _ in 0..2 {
            store.plan_cache.lock().unwrap().record(
                namespace.clone(),
                key.clone(),
                Plan { index: 0, works: 1 },
            );
        }
        let engine = Engine::new(Arc::clone(&store));
        std::thread::scope(|scope| {
            let (ready_tx, ready_rx) = mpsc::sync_channel(0);
            let (go_tx, go_rx) = mpsc::sync_channel(0);
            let (reply_tx, reply_rx) = mpsc::channel();
            let engine = Arc::clone(&engine);
            scope.spawn(move || {
                let mut context = Context::new(engine).unwrap();
                ready_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                let response = context.execute(
                    &doc! {"planCacheClear": "rows", "maxTimeMS": 10, "$db": "deadline_cache"},
                    1,
                );
                let _ = reply_tx.send(response);
            });
            ready_rx.recv().unwrap();
            let gate = store.gate.lock().unwrap();
            go_tx.send(()).unwrap();
            let reply = reply_rx.recv_timeout(Duration::from_secs(2));
            // Release even after a failed timeout assertion so the worker can exit.
            drop(gate);
            let reply = reply.expect("cache clear must expire while the gate is still held");
            assert_eq!(reply.get_i32("code"), Ok(50), "{reply:?}");
            assert_eq!(reply.get_str("errmsg"), Ok("operation exceeded time limit"));
        });
        assert!(store
            .plan_cache
            .lock()
            .unwrap()
            .get(&namespace, &key)
            .is_some());
        let mut context = Context::new(engine).unwrap();
        let reply = context.execute(
            &doc! {"planCacheClear": "rows", "maxTimeMS": 60_000, "$db": "deadline_cache"},
            1,
        );
        assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
        assert!(store
            .plan_cache
            .lock()
            .unwrap()
            .get(&namespace, &key)
            .is_none());
    }

    #[test]
    fn clear_command_removes_warmed_choices_without_writing_or_affecting_other_namespaces() {
        use crate::document::{Context, Engine};
        use crate::plan_cache::Key;
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for collection in ["rows", "other"] {
                    for id in 1..=300 {
                        tx.insert("cache", collection, &doc! {"_id": id, "value": "before"})?;
                    }
                }
                Ok(())
            })
            .unwrap();
        let namespaces = store
            .transaction(&mut worker, |tx| {
                Ok([
                    tx.plan_cache_namespace("cache", "rows")?.unwrap(),
                    tx.plan_cache_namespace("cache", "other")?.unwrap(),
                ])
            })
            .unwrap();
        drop(worker);
        let mut context = Context::new(Engine::new(Arc::clone(&store))).unwrap();
        let filter = doc! {"$and": [
            {"$or": [{"_id": {"$gte": 1, "$lt": 151}}, {"_id": {"$gte": 152, "$lt": 301}}]},
            {"_id": {"$lte": 300}}
        ]};
        let keys = [false, true].map(|strict| {
            Key::new(
                &Query::parse(&filter).unwrap(),
                vec!["_id".into(), "value".into()],
                None,
                strict,
            )
            .unwrap()
        });
        let cases = [
            (doc! {}, None, false),
            (
                doc! {"query": &filter, "projection": {"value": 1}},
                None,
                false,
            ),
            (
                doc! {"query": &filter, "projection": {"renamed": "$value"}},
                None,
                false,
            ),
            (
                doc! {"query": &filter, "projection": {"value": 1}, "sort": {"$natural": 1}},
                None,
                false,
            ),
            (
                doc! {"query": &filter, "projection": {"other": 1}},
                None,
                true,
            ),
            (doc! {"query": &filter, "sort": null}, Some(2), true),
            (doc! {"apiVersion": "1", "apiStrict": true}, Some(323), true),
            (doc! {"help": true}, None, true),
        ];
        for (extra, error, retained) in cases {
            for collection in ["rows", "other"] {
                for strict in [false, true] {
                    for _ in 0..2 {
                        let response = context.execute(&doc! {"find": collection, "filter": &filter, "projection": {"value": 1}, "batchSize": 1000, "apiVersion": "1", "apiStrict": strict, "$db": "cache"}, 1);
                        assert_eq!(response.get_f64("ok"), Ok(1.0), "{response:?}");
                        assert_eq!(
                            response.get_document("cursor").unwrap().get_i64("id"),
                            Ok(0)
                        );
                    }
                }
            }
            for namespace in &namespaces {
                for key in &keys {
                    assert!(store
                        .plan_cache
                        .lock()
                        .unwrap()
                        .get(namespace, key)
                        .is_some());
                }
            }
            let before = store.database.applied().unwrap().index;
            let mut command = doc! {"planCacheClear": "rows", "$db": "cache"};
            command.extend(extra);
            let response = context.execute(&command, 1);
            assert_eq!(
                response.get_i32("code").ok(),
                error,
                "{command:?}: {response:?}"
            );
            assert_eq!(
                response.get_f64("ok"),
                Ok(if error.is_some() { 0.0 } else { 1.0 })
            );
            assert_eq!(store.database.applied().unwrap().index, before);
            for (index, namespace) in namespaces.iter().enumerate() {
                for key in &keys {
                    assert_eq!(
                        store
                            .plan_cache
                            .lock()
                            .unwrap()
                            .get(namespace, key)
                            .is_some(),
                        index == 1 || retained,
                        "{command:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn cache_rename_and_drop_changes_follow_committed_catalog_operations() {
        use crate::plan_cache::{Key, Namespace, Plan};
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let (source, target) = store
            .transaction(&mut worker, |tx| {
                for collection in ["source", "target"] {
                    tx.insert("cache", collection, &doc! {"_id":1})?;
                }
                let mut namespace = |collection: &str| -> Result<Namespace> {
                    Ok(Namespace {
                        database: "cache".into(),
                        collection: collection.into(),
                        generation: tx.collection_generation("cache", collection)?.unwrap(),
                    })
                };
                Ok((namespace("source")?, namespace("target")?))
            })
            .unwrap();
        let key = Key::new(
            &Query::parse(&doc! {"value":1}).unwrap(),
            Vec::new(),
            None,
            false,
        )
        .unwrap();
        store
            .transaction(&mut worker, |tx| {
                let mut cache = tx.plan_cache()?;
                for _ in 0..2 {
                    cache.record(source.clone(), key.clone(), Plan { index: 1, works: 2 });
                    cache.record(target.clone(), key.clone(), Plan { index: 0, works: 1 });
                }
                Ok(())
            })
            .unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.rename_collection(("cache", "source"), ("cache", "target"), true)?;
            Err(Error::bad_value("abort rename"))
        });
        assert!(aborted.is_err());
        store
            .transaction(&mut worker, |tx| {
                let mut cache = tx.plan_cache()?;
                assert_eq!(cache.get(&source, &key).unwrap().index, 1);
                assert_eq!(cache.get(&target, &key).unwrap().index, 0);
                Ok(())
            })
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.rename_collection(("cache", "source"), ("cache", "target"), true)
            })
            .unwrap();
        let renamed = Namespace {
            collection: "target".into(),
            ..source.clone()
        };
        store
            .transaction(&mut worker, |tx| {
                let mut cache = tx.plan_cache()?;
                assert!(cache.get(&source, &key).is_none());
                assert!(cache.get(&target, &key).is_none());
                assert_eq!(cache.get(&renamed, &key).unwrap().index, 1);
                Ok(())
            })
            .unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.drop_database("cache")?;
            Err(Error::bad_value("abort drop"))
        });
        assert!(aborted.is_err());
        assert!(store
            .transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&renamed, &key)))
            .unwrap()
            .is_some());
        store
            .transaction(&mut worker, |tx| tx.drop_database("cache"))
            .unwrap();
        assert!(store
            .transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&renamed, &key)))
            .unwrap()
            .is_none());
    }
    use crate::codec;

    #[test]
    fn aggregation_source_stops_without_lookahead_and_preserves_read_only_position() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for id in 0..4 {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("test", "rows", &doc! { "_id": id })
                })
                .unwrap();
        }
        let position = store.database.applied().unwrap().index;
        let mut continuation = None;
        let mut seen = Vec::new();
        let exhausted = store
            .transaction(&mut worker, |tx| {
                tx.visit_documents_after(
                    "test",
                    "rows",
                    None,
                    ScanOrder::Natural(false).into(),
                    |key, document| {
                        continuation = Some(key.to_vec());
                        seen.push(document.get_i32("_id").unwrap());
                        Ok(false)
                    },
                )
            })
            .unwrap();
        assert!(!exhausted);
        assert_eq!(seen, [0]);
        let failed: Result<bool> = store.transaction(&mut worker, |tx| {
            tx.visit_documents_after(
                "test",
                "rows",
                continuation.as_deref(),
                ScanOrder::Natural(false).into(),
                |_, _| Err(Error::bad_value("consumer failed")),
            )
        });
        assert_eq!(failed.unwrap_err().code, 2);
        let exhausted = store
            .transaction(&mut worker, |tx| {
                tx.visit_documents_after(
                    "test",
                    "rows",
                    continuation.as_deref(),
                    ScanOrder::Natural(false).into(),
                    |_, document| {
                        seen.push(document.get_i32("_id").unwrap());
                        Ok(true)
                    },
                )
            })
            .unwrap();
        assert!(exhausted);
        assert_eq!(seen, [0, 1, 2, 3]);
        assert_eq!(store.database.applied().unwrap().index, position);
    }

    #[test]
    fn filtered_array_updates_rollback_noops_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let original =
            doc! { "_id": 1, "a": [{ "x": 1_i64, "b": [1, 2] }, { "x": 2_i64, "b": [3] }], "z": 1 };
        let expected =
            doc! { "_id": 1, "a": [{ "x": 2_i64, "b": [1, 4] }, { "x": 2_i64, "b": [3] }], "z": 1 };
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let query = Query::parse(&doc! { "_id": 1 }).unwrap();
            let filters = vec![
                Bson::Document(doc! { "i.x": 1 }),
                Bson::Document(doc! { "j": { "$gt": 1 } }),
            ];
            let update = doc! { "$inc": { "a.$[i].x": 1, "a.$[i].b.$[j]": 2 } };
            let mut failing = update.clone();
            failing.insert("$set", doc! { "z.x": 1 });
            let failing = Update::parse(&Bson::Document(failing), false, &filters).unwrap();
            let position = store.database.applied().unwrap().index;
            let result = store.transaction(&mut worker, |tx| {
                tx.update_next("test", "rows", None, &query, &failing, false)
            });
            assert_eq!(result.err().unwrap().code, 28);
            assert_eq!(store.database.applied().unwrap().index, position);
            let unchanged = store
                .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                .unwrap()
                .unwrap();
            assert_eq!(
                codec::encode(&unchanged).unwrap(),
                codec::encode(&original).unwrap()
            );
            let update = Update::parse(&Bson::Document(update), false, &filters).unwrap();
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            // Both outer elements now fail i.x=1, so this is a true no-op.
            assert!(
                !store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            let conflict = Update::parse(
                &Bson::Document(doc! {
                    "$set": { "a.$[].x": 3, "a.$[i].x": 4 }
                }),
                false,
                &[Bson::Document(doc! { "i.b": 3 })],
            )
            .unwrap();
            let result = store.transaction(&mut worker, |tx| {
                tx.update_next("test", "rows", None, &query, &conflict, false)
            });
            assert_eq!(result.err().unwrap().code, 40);
            assert_eq!(store.database.applied().unwrap().index, position + 1);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reopened = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            codec::encode(&reopened).unwrap(),
            codec::encode(&expected).unwrap()
        );
    }

    #[test]
    fn array_noops_forced_writes_and_failures_preserve_durable_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let original = doc! { "_id": 1, "a": [1_i64, 2], "empty": [], "z": 1 };
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let query = Query::parse(&doc! { "_id": 1 }).unwrap();
            let mut position = store.database.applied().unwrap().index;
            for (document, modified) in [
                (doc! { "$push": { "a": { "$each": [] } } }, false),
                (doc! { "$push": { "a": { "$each": [], "$sort": 1 } } }, true),
                (
                    doc! { "$push": { "empty": { "$each": [], "$sort": 1 } } },
                    false,
                ),
                (
                    doc! { "$push": { "empty": { "$each": [1], "$slice": 0 } } },
                    true,
                ),
                (doc! { "$addToSet": { "a": { "$each": [1, 2.0] } } }, false),
                (doc! { "$pop": { "empty": -1 } }, false),
                (doc! { "$pull": { "a": { "$gt": 3 } } }, false),
                (doc! { "$pullAll": { "a": [3, 4] } }, false),
            ] {
                let update = Update::parse(&Bson::Document(document), false, &[]).unwrap();
                let step = store
                    .transaction(&mut worker, |tx| {
                        tx.update_next("test", "rows", None, &query, &update, false)
                    })
                    .unwrap()
                    .unwrap();
                assert_eq!(step.modified, modified);
                position += u64::from(modified);
                assert_eq!(store.database.applied().unwrap().index, position);
            }
            for operation in [
                doc! { "$push": { "a": 3 } },
                doc! { "$addToSet": { "a": 3 } },
                doc! { "$pop": { "a": -1 } },
                doc! { "$pull": { "a": { "$gt": 0 } } },
                doc! { "$pullAll": { "a": [1, 2] } },
            ] {
                let mut document = operation;
                document.insert("$set", doc! { "z.x": 2 });
                let update = Update::parse(&Bson::Document(document), false, &[]).unwrap();
                let failed = store.transaction(&mut worker, |tx| {
                    tx.update_next("test", "rows", None, &query, &update, false)
                });
                assert_eq!(failed.err().unwrap().code, 28);
                assert_eq!(store.database.applied().unwrap().index, position);
            }
            let updated = store
                .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                .unwrap()
                .unwrap();
            assert_eq!(
                codec::encode(&updated).unwrap(),
                codec::encode(&original).unwrap()
            );
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reopened = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            codec::encode(&reopened).unwrap(),
            codec::encode(&original).unwrap()
        );
    }

    #[test]
    fn current_date_commits_even_when_milliseconds_are_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let date = bson::DateTime::from_millis(123_456);
        let original = doc! { "_id": 1, "date": date };
        {
            let mut store = Store::open(directory.path()).unwrap();
            Arc::get_mut(&mut store).unwrap().clock = Arc::new(Clock::with_date(date));
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let position = store.database.applied().unwrap().index;
            let query = Query::parse(&doc! { "_id": 1 }).unwrap();
            for (index, operand) in [
                Bson::Boolean(true),
                Bson::Boolean(false),
                Bson::Document(doc! { "$type": "date" }),
            ]
            .into_iter()
            .enumerate()
            {
                let update = Update::parse(
                    &Bson::Document(doc! { "$currentDate": { "date": operand } }),
                    false,
                    &[],
                )
                .unwrap();
                let step = store
                    .transaction(&mut worker, |tx| {
                        tx.update_next("test", "rows", None, &query, &update, false)
                    })
                    .unwrap()
                    .unwrap();
                assert!(step.modified);
                assert_eq!(
                    store.database.applied().unwrap().index,
                    position + index as u64 + 1
                );
            }
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reopened = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::codec::encode(&reopened).unwrap(),
            crate::codec::encode(&original).unwrap()
        );
    }

    #[test]
    fn arithmetic_nan_commits_while_binary_identical_set_is_read_only() {
        let directory = tempfile::tempdir().unwrap();
        let original = doc! { "_id": 1, "value": f64::NAN };
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let query = Query::parse(&doc! { "_id": 1 }).unwrap();
            let position = store.database.applied().unwrap().index;
            for (document, changed) in [
                (doc! { "$set": { "value": f64::NAN } }, false),
                (doc! { "$inc": { "value": 0 } }, true),
            ] {
                let update = Update::parse(&Bson::Document(document), false, &[]).unwrap();
                let step = store
                    .transaction(&mut worker, |tx| {
                        tx.update_next("test", "rows", None, &query, &update, false)
                    })
                    .unwrap()
                    .unwrap();
                assert_eq!(step.modified, changed);
                assert_eq!(
                    store.database.applied().unwrap().index,
                    position + u64::from(changed)
                );
            }
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reopened = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::codec::encode(&reopened).unwrap(),
            crate::codec::encode(&original).unwrap()
        );
    }

    #[test]
    fn pipeline_snapshots_atomic_failures_noops_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let original = doc! { "_id": 1, "a": 2, "b": 3 };
        let parse = |stages: Vec<Document>| {
            Update::parse(
                &Bson::Array(stages.into_iter().map(Bson::Document).collect()),
                false,
                &[],
            )
            .unwrap()
        };
        let query = Query::parse(&doc! { "_id": 1 }).unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let position = store.database.applied().unwrap().index;
            for stages in [
                vec![],
                vec![doc! { "$replaceWith": "$$ROOT" }],
                vec![doc! { "$set": { "_id": 2 } }, doc! { "$set": { "_id": 1 } }],
            ] {
                let update = parse(stages);
                assert!(
                    !store
                        .transaction(&mut worker, |tx| tx
                            .update_next("test", "rows", None, &query, &update, false))
                        .unwrap()
                        .unwrap()
                        .modified
                );
                assert_eq!(store.database.applied().unwrap().index, position);
            }
            for (last, code) in [
                (doc! { "$replaceWith": "$a" }, 40228),
                (doc! { "$set": { "_id": 2 } }, 66),
            ] {
                let update = parse(vec![doc! { "$set": { "a": 9 } }, last]);
                assert_eq!(
                    store
                        .transaction(&mut worker, |tx| tx
                            .update_next("test", "rows", None, &query, &update, false))
                        .err()
                        .unwrap()
                        .code,
                    code
                );
                assert_eq!(store.database.applied().unwrap().index, position);
            }
            let update = parse(vec![
                doc! { "$set": { "a": "$b", "b": "$a" } },
                doc! { "$set": { "copy": "$a" } },
            ]);
            let failed: Result<()> = store.transaction(&mut worker, |tx| {
                assert!(
                    tx.update_next("test", "rows", None, &query, &update, false)?
                        .unwrap()
                        .modified
                );
                Err(Error::bad_value("abort prepared pipeline update"))
            });
            assert!(failed.is_err());
            assert_eq!(store.database.applied().unwrap().index, position);
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                    .unwrap()
                    .unwrap(),
                original
            );
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            let remove_id = parse(vec![doc! { "$unset": "_id" }]);
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &remove_id, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 2);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                .unwrap()
                .unwrap(),
            doc! { "_id": 1, "a": 3, "b": 2, "copy": 3 }
        );
    }

    #[test]
    fn conditional_updates_preserve_noops_rollback_and_durable_types() {
        let directory = tempfile::tempdir().unwrap();
        let original = doc! { "_id": 1, "a": 7i64, "b": false };
        let query = Query::parse(&doc! { "_id": 1 }).unwrap();
        let parse = |stages: Vec<Document>| {
            Update::parse(
                &Bson::Array(stages.into_iter().map(Bson::Document).collect()),
                false,
                &[],
            )
            .unwrap()
        };
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("test", "rows", &original))
                .unwrap();
            let position = store.database.applied().unwrap().index;
            let noop = parse(vec![doc! { "$set": {
                "a": { "$cond": [{ "$and": ["$a", { "$not": ["$b"] }] }, "$a", { "$slice": [1, 1] }] },
                "absent": { "$ifNull": ["$missing", "$$REMOVE"] }
            } }]);
            assert!(
                !store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &noop, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position);

            let failure = parse(vec![
                doc! { "$set": { "a": 8 } },
                doc! { "$set": {
                    "b": { "$switch": { "branches": [{ "case": "$b", "then": true }] } }
                } },
            ]);
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &failure, false))
                    .err()
                    .unwrap()
                    .code,
                40066
            );
            assert_eq!(store.database.applied().unwrap().index, position);
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                    .unwrap()
                    .unwrap(),
                original
            );

            let update = parse(vec![doc! { "$set": {
                "picked": { "$switch": { "branches": [
                    { "case": "$b", "then": { "$slice": [1, 1] } },
                    { "case": { "$or": ["$b", "$a"] }, "then": { "$ifNull": ["$missing", "$a"] } }
                ] } }
            } }]);
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            assert!(
                !store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let reopened = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            codec::encode(&reopened).unwrap(),
            codec::encode(&doc! { "_id": 1, "a": 7i64, "b": false, "picked": 7i64 }).unwrap()
        );
    }

    #[test]
    fn expression_filters_preserve_atomic_updates_noops_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let less = Query::parse(&doc! { "$expr": { "$lt": ["$a", "$b"] } }).unwrap();
        let equal = Query::parse(&doc! { "$expr": { "$eq": ["$a", "$b"] } }).unwrap();
        let bad = Query::parse(&doc! { "$expr": { "$slice": ["$a", 1] } }).unwrap();
        let update =
            Update::parse(&Bson::Document(doc! { "$set": { "a": 2_i64 } }), false, &[]).unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("test", "rows", &doc! { "_id": 1, "a": 1_i64, "b": 2 })
                })
                .unwrap();
            let position = store.database.applied().unwrap().index;
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &less, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            assert!(store
                .transaction(&mut worker, |tx| tx
                    .update_next("test", "rows", None, &less, &update, false))
                .unwrap()
                .is_none());
            assert!(
                !store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &equal, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
            assert_eq!(store.database.applied().unwrap().index, position + 1);
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &bad, &update, false))
                    .err()
                    .unwrap()
                    .code,
                28724
            );
            let generation = store
                .transaction(&mut worker, |tx| tx.collection_generation("test", "rows"))
                .unwrap();
            let failure: Result<()> = store.transaction(&mut worker, |tx| {
                assert!(tx
                    .delete_next("test", "rows", generation, None, &equal)?
                    .is_some());
                Err(Error::bad_value("abort expression-filtered deletion"))
            });
            assert!(failure.is_err());
            assert_eq!(store.database.applied().unwrap().index, position + 1);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let row = store
            .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            codec::encode(&row).unwrap(),
            codec::encode(&doc! { "_id": 1, "a": 2_i64, "b": 2 }).unwrap()
        );
        assert!(equal.matches(&row).unwrap());
    }

    #[test]
    fn staged_deletes_abort_the_current_batch_and_keep_prior_commits() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let query = Query::parse(&doc! { "$expr": { "$slice": ["$a", 1] } }).unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..12 {
                    let value = if id == 11 {
                        Bson::Int32(1)
                    } else {
                        Bson::Array(vec![Bson::Int32(1)])
                    };
                    tx.insert("test", "rows", &doc! { "_id": id, "a": value })?;
                }
                Ok(())
            })
            .unwrap();
        let generation = store
            .transaction(&mut worker, |tx| tx.collection_generation("test", "rows"))
            .unwrap();
        let position = store.database.applied().unwrap().index;
        let first = store
            .transaction(&mut worker, |tx| {
                tx.delete_batch("test", "rows", generation, None, &query)
            })
            .unwrap();
        assert_eq!(first.count, 10);
        assert!(!first.exhausted);
        assert_eq!(store.database.applied().unwrap().index, position + 1);
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.delete_batch(
                    "test",
                    "rows",
                    generation,
                    first.after.as_deref(),
                    &query
                ))
                .err()
                .unwrap()
                .code,
            28724
        );
        assert_eq!(store.database.applied().unwrap().index, position + 1);
        let rows = store
            .transaction(&mut worker, |tx| tx.scan("test", "rows", None, 20))
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|(_, row)| row.get_i32("_id").unwrap())
                .collect::<Vec<_>>(),
            vec![10, 11]
        );
    }

    #[test]
    fn updates_rollback_reopen_and_reject_recreated_collection() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("test", "rows", &doc! { "_id": 1, "value": 0 })?;
                    tx.insert("test", "rows", &doc! { "_id": 2, "value": 0 })?;
                    Ok(())
                })
                .unwrap();
            let mut query = Query::parse(&doc! { "value": 0 }).unwrap();
            query.normalize();
            let update =
                Update::parse(&Bson::Document(doc! { "$set": { "value": 1 } }), true, &[]).unwrap();
            let failed: Result<()> = store.transaction(&mut worker, |tx| {
                assert!(
                    tx.update_next("test", "rows", None, &query, &update, false)?
                        .unwrap()
                        .modified
                );
                Err(Error::bad_value("abort after document update"))
            });
            assert!(failed.is_err());
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(1)))
                    .unwrap()
                    .unwrap()["value"],
                Bson::Int32(0)
            );
            let step = store
                .transaction(&mut worker, |tx| {
                    tx.update_next("test", "rows", None, &query, &update, false)
                })
                .unwrap()
                .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.drop_collection("test", "rows")?;
                    tx.insert("test", "rows", &doc! { "_id": 3, "value": 0 })?;
                    Ok(())
                })
                .unwrap();
            let error = store
                .transaction(&mut worker, |tx| {
                    tx.update_next(
                        "test",
                        "rows",
                        step.continuation.as_ref(),
                        &query,
                        &update,
                        false,
                    )
                })
                .err()
                .unwrap();
            assert_eq!(error.code, 175);
            assert!(
                store
                    .transaction(&mut worker, |tx| tx
                        .update_next("test", "rows", None, &query, &update, false))
                    .unwrap()
                    .unwrap()
                    .modified
            );
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(3)))
                .unwrap()
                .unwrap()["value"],
            Bson::Int32(1)
        );
    }

    #[test]
    fn concurrent_upserts_match_and_insert_in_one_transaction() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let inserted = std::thread::scope(|scope| {
            let workers = (0..16)
                .map(|value| {
                    let store = store.clone();
                    scope.spawn(move || {
                        let mut worker = store.attach_worker().unwrap();
                        let mut query = Query::parse(&doc! { "key": 42 }).unwrap();
                        query.normalize();
                        let update = Update::parse(
                            &Bson::Document(doc! { "$setOnInsert": { "value": value } }),
                            false,
                            &[],
                        )
                        .unwrap();
                        store
                            .transaction(&mut worker, |tx| {
                                tx.update_next("test", "rows", None, &query, &update, true)
                            })
                            .unwrap()
                            .unwrap()
                            .inserted
                            .is_some()
                    })
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| usize::from(worker.join().unwrap()))
                .sum::<usize>()
        });
        assert_eq!(inserted, 1);
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.scan("test", "rows", None, 100))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn filtered_deletion_rolls_back_and_cannot_resume_in_a_recreated_collection() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let query = Query::parse(&doc! { "score": { "$gte": 2 } }).unwrap();
        let generation = store
            .transaction(&mut worker, |tx| {
                for id in 0..5 {
                    tx.insert("test", "items", &doc! { "_id": id, "score": id })?;
                }
                tx.collection_generation("test", "items")
            })
            .unwrap();
        let failed: Result<()> = store.transaction(&mut worker, |tx| {
            assert!(tx
                .delete_next("test", "items", generation, None, &query)?
                .is_some());
            Err(Error::bad_value("abort after matching deletion"))
        });
        assert!(failed.is_err());
        let after = store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("test", "items", &Bson::Int32(2))?.is_some());
                tx.delete_next("test", "items", generation, None, &query)
            })
            .unwrap()
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("test", "items", &Bson::Int32(2))?.is_none());
                assert!(tx.get("test", "items", &Bson::Int32(1))?.is_some());
                tx.drop_collection("test", "items")?;
                tx.insert("test", "items", &doc! { "_id": 3, "score": 3 })?;
                Ok(())
            })
            .unwrap();
        let error = store
            .transaction(&mut worker, |tx| {
                tx.delete_next("test", "items", generation, Some(&after), &query)
            })
            .unwrap_err();
        assert_eq!(error.code, 175);
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("test", "items", &Bson::Int32(3))?.is_some());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn database_drop_is_atomic_and_cleanup_survives_repeated_drops_and_restart() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    // Both earlier catalog formats default to the original
                    // database epoch and participate in the same drop.
                    tx.inner.insert(
                        tx.table,
                        &catalog_key("dropped", "c00")?,
                        &ObjectId::new().bytes(),
                    )?;
                    tx.create_collection("dropped", "c01")?;
                    let key = catalog_key("dropped", "c01")?;
                    let mut previous: Document =
                        bson::from_slice(&tx.inner.get(tx.table, &key)?.unwrap()).unwrap();
                    previous.remove("databaseEpoch");
                    tx.inner
                        .put(tx.table, &key, &bson::to_vec(&previous).unwrap())?;
                    for collection in 0..12 {
                        for id in 0..3 {
                            tx.insert(
                                "dropped",
                                &format!("c{collection:02}"),
                                &doc! { "_id": id },
                            )?;
                        }
                    }
                    tx.insert("other", "sentinel", &doc! { "_id": 1 })?;
                    Ok(())
                })
                .unwrap();
            let aborted: Result<()> = store.transaction(&mut worker, |tx| {
                tx.drop_database("dropped")?;
                assert!(tx.get("dropped", "c00", &Bson::Int32(0))?.is_none());
                Err(Error::bad_value("abort database drop"))
            });
            assert!(aborted.is_err());
            store
                .transaction(&mut worker, |tx| {
                    assert!(tx.get("dropped", "c00", &Bson::Int32(0))?.is_some());
                    assert!(tx.inner.scan(tx.table, &[3], Some(&[5]), 100)?.is_empty());
                    tx.drop_database("dropped")
                })
                .unwrap();
        }
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for collection in 0..12 {
                        assert!(tx
                            .get("dropped", &format!("c{collection:02}"), &Bson::Int32(0))?
                            .is_none());
                    }
                    assert!(tx
                        .list_collections("dropped", &doc! {}, false)?
                        .page(100)?
                        .0
                        .is_empty());
                    // Overwrite stale catalog slots both before and after the
                    // cleanup scan's first continuation position.
                    tx.insert("dropped", "c00", &doc! { "_id": 90 })?;
                    tx.insert("other", "move", &doc! { "_id": 91 })?;
                    tx.rename_collection(("other", "move"), ("dropped", "c10"), false)?;
                    Ok(())
                })
                .unwrap();
            assert!(store.reclaim_batch(&mut worker).unwrap());
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("dropped", "c00", &Bson::Int32(90))?.is_some());
                assert!(tx.get("dropped", "c10", &Bson::Int32(91))?.is_some());
                tx.drop_database("dropped")?;
                tx.insert("dropped", "c02", &doc! { "_id": 92 })?;
                tx.insert("other", "move", &doc! { "_id": 93 })?;
                tx.rename_collection(("other", "move"), ("dropped", "c11"), false)?;
                Ok(())
            })
            .unwrap();
        let mut finished = false;
        for _ in 0..100 {
            if !store.reclaim_batch(&mut worker).unwrap() {
                finished = true;
                break;
            }
        }
        assert!(finished);
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("dropped", "c00", &Bson::Int32(90))?.is_none());
                assert!(tx.get("dropped", "c10", &Bson::Int32(91))?.is_none());
                assert!(tx.get("dropped", "c02", &Bson::Int32(92))?.is_some());
                assert!(tx.get("dropped", "c11", &Bson::Int32(93))?.is_some());
                assert!(tx.get("other", "sentinel", &Bson::Int32(1))?.is_some());
                assert_eq!(tx.inner.scan(tx.table, &[0], Some(&[1]), 100)?.len(), 3);
                assert_eq!(tx.inner.scan(tx.table, &[1], Some(&[2]), 100)?.len(), 3);
                assert!(tx.inner.scan(tx.table, &[2], Some(&[3]), 100)?.is_empty());
                assert!(tx.inner.scan(tx.table, &[4], Some(&[5]), 100)?.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn catalog_snapshot_exceeds_one_batch_and_survives_database_drop() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let suffix = "x".repeat(220);
        let count = 45_000;
        // Populate actual catalog records in bounded transactions; individual
        // wire create calls would add thousands of unrelated fsyncs here.
        for offset in (0..count).step_by(200) {
            store
                .transaction(&mut worker, |tx| {
                    for index in offset..(offset + 200).min(count) {
                        tx.create_collection("large", &format!("c{index:05}{suffix}"))?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut snapshot = store
            .transaction(&mut worker, |tx| {
                tx.list_collections("large", &doc! {}, false)
            })
            .unwrap();
        assert!(snapshot.retained_bytes() < 16 * 1024);
        store
            .transaction(&mut worker, |tx| {
                let selected = format!("c00000{suffix}");
                let mut filtered =
                    tx.list_collections("large", &doc! { "name": &selected }, true)?;
                assert_eq!(
                    filtered.page(10)?,
                    (vec![doc! { "name": selected, "type": "collection" }], false)
                );
                tx.drop_database("large")?;
                tx.create_collection("large", "new")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(snapshot.page(0).unwrap(), (vec![], true));
        let mut seen = 0;
        let mut total_bytes = 0;
        let mut batches = 0;
        loop {
            let (rows, more) = snapshot.page(100_000).unwrap();
            let bytes: usize = rows
                .iter()
                .map(|row| bson::to_vec(row).unwrap().len())
                .sum();
            assert!(bytes <= MAX_BSON_BYTES);
            total_bytes += bytes;
            for row in rows {
                assert_eq!(row.get_str("name").unwrap(), format!("c{seen:05}{suffix}"));
                seen += 1;
            }
            batches += 1;
            if !more {
                break;
            }
        }
        assert_eq!(seen, count);
        assert!(total_bytes > MAX_BSON_BYTES && batches > 1);
    }

    #[test]
    fn dropped_collection_cleanup_resumes_after_reopen_without_removing_new_rows() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for id in 0..9 {
                        tx.insert("test", "items", &doc! { "_id": id })?;
                    }
                    assert!(tx.drop_collection("test", "items")?);
                    tx.insert("test", "items", &doc! { "_id": 99 })?;
                    assert!(tx.get("test", "items", &Bson::Int32(0))?.is_none());
                    Ok(())
                })
                .unwrap();
            assert!(store.reclaim_batch(&mut worker).unwrap());
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut completed = false;
        for _ in 0..10 {
            if !store.reclaim_batch(&mut worker).unwrap() {
                completed = true;
                break;
            }
        }
        assert!(completed);
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.get("test", "items", &Bson::Int32(99))?.is_some());
                assert!(tx.get("test", "items", &Bson::Int32(0))?.is_none());
                assert_eq!(tx.inner.scan(tx.table, &[1], Some(&[2]), 100)?.len(), 1);
                assert!(tx.inner.scan(tx.table, &[2], Some(&[3]), 100)?.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn legacy_catalog_rename_and_failed_replacement_preserve_identity() {
        let directory = tempfile::tempdir().unwrap();
        let identity;
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            identity = store
                .transaction(&mut worker, |tx| {
                    let legacy = ObjectId::new().bytes();
                    tx.inner
                        .insert(tx.table, &catalog_key("test", "legacy")?, &legacy)?;
                    tx.insert("test", "legacy", &doc! { "_id": 1 })?;
                    tx.insert("test", "target", &doc! { "_id": 2 })?;
                    let before = tx.metadata("test", "legacy", false)?.unwrap();
                    tx.rename_collection(("test", "legacy"), ("test", "renamed"), false)?;
                    let after = tx.metadata("test", "renamed", false)?.unwrap();
                    assert_eq!(before.uuid, after.uuid);
                    assert_eq!(before.generation, after.generation);
                    assert!(tx.get("test", "renamed", &Bson::Int32(1))?.is_some());
                    Ok(before.uuid)
                })
                .unwrap();
            let failed: Result<()> = store.transaction(&mut worker, |tx| {
                tx.rename_collection(("test", "renamed"), ("test", "target"), true)?;
                Err(Error::bad_value("abort after namespace changes"))
            });
            assert!(failed.is_err());
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.metadata("test", "renamed", false)?.unwrap().uuid,
                    identity
                );
                assert!(tx.get("test", "renamed", &Bson::Int32(1))?.is_some());
                assert!(tx.get("test", "target", &Bson::Int32(2))?.is_some());
                assert!(tx.inner.scan(tx.table, &[2], Some(&[3]), 1)?.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn digest_collision_does_not_alias_another_document() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let wanted = Bson::String("a".repeat(MAX_KEY_BYTES));
        let other = Bson::String("b".repeat(MAX_KEY_BYTES));
        let encoded = encode_id(&wanted).unwrap();
        store
            .transaction(&mut worker, |tx| {
                let namespace = tx.collection("test", "collision", true)?.unwrap();
                // Place a distinct identifier in the same digest bucket to model
                // a collision without weakening the production hash function.
                let mut occupied = large_identifier_prefix(&namespace, &encoded);
                occupied.extend(0u64.to_be_bytes());
                tx.inner.insert(
                    tx.table,
                    &occupied,
                    &bson::to_vec(&doc! { "_id": other.clone() }).unwrap(),
                )?;
                assert!(tx.get("test", "collision", &wanted)?.is_none());
                tx.insert(
                    "test",
                    "collision",
                    &doc! { "_id": wanted.clone(), "marker": "wanted" },
                )?;
                Ok(())
            })
            .unwrap();
        let duplicate = store
            .transaction(&mut worker, |tx| {
                tx.insert("test", "collision", &doc! { "_id": wanted.clone() })
            })
            .unwrap_err();
        assert_eq!(duplicate.code, 11000);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.get("test", "collision", &wanted)?
                        .unwrap()
                        .get_str("marker")
                        .unwrap(),
                    "wanted"
                );
                assert!(tx.delete("test", "collision", &wanted)?);
                assert!(tx.get("test", "collision", &wanted)?.is_none());
                let remaining = tx.scan_batch("test", "collision", None, 10)?;
                assert_eq!(remaining.rows.len(), 1);
                assert_eq!(remaining.rows[0].1.get("_id"), Some(&other));
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn index_catalog_reads_persist_identity_and_require_ready_roots() {
        use crate::index_catalog::Target;
        let directory = tempfile::tempdir().unwrap();
        let identity;
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            identity = store
                .transaction(&mut worker, |tx| {
                    tx.create_collection("catalog", "rows")?;
                    Ok(tx.metadata("catalog", "rows", false)?.unwrap().uuid)
                })
                .unwrap();
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let position = store.database.applied().unwrap();
        let (name, mut snapshot, _) = store
            .transaction(&mut worker, |tx| {
                tx.list_indexes("catalog", &Target::Uuid(identity), true)
            })
            .unwrap();
        assert_eq!(name, "rows");
        assert_eq!(store.database.applied().unwrap(), position);
        assert_eq!(snapshot.page(0).unwrap(), (vec![], true));
        store
            .transaction(&mut worker, |tx| tx.drop_database("catalog"))
            .unwrap();
        assert_eq!(
            snapshot.page(1).unwrap(),
            (
                vec![doc! {
                    "spec": {"v": 2, "key": {"_id": 1}, "name": "_id_"}
                }],
                false
            )
        );
        for target in [Target::Uuid(identity), Target::Name("rows".into())] {
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| {
                        tx.list_indexes("catalog", &target, false)
                    })
                    .err()
                    .unwrap()
                    .code,
                26
            );
        }
        store
            .transaction(&mut worker, |tx| tx.create_collection("catalog", "rows"))
            .unwrap();
        // A corrupt or unfinished root must not be advertised as a ready index.
        store
            .transaction(&mut worker, |tx| {
                let metadata = tx.metadata("catalog", "rows", false)?.unwrap();
                let mut tree = Tree::new(&mut tx.inner, tx.table, metadata.id, false);
                let mut root = tree.root()?.unwrap();
                root.ready = false;
                tree.save_root(&root)
            })
            .unwrap();
        let position = store.database.applied().unwrap();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| {
                    tx.list_indexes("catalog", &Target::Name("rows".into()), false)
                })
                .err()
                .unwrap()
                .code,
            1
        );
        assert_eq!(store.database.applied().unwrap(), position);
    }

    #[test]
    fn bounded_identifier_scans_seek_without_fetching_excluded_records() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..32 {
                    tx.insert("bounded", "rows", &doc! {"_id": id})?;
                }
                // An excluded document is deliberately unreadable. Bounds must
                // seek past it using index keys, before attempting BSON decoding.
                let metadata = tx.metadata("bounded", "rows", false)?.unwrap();
                let key = tx.key_for_record(&metadata, &0.into())?;
                tx.inner.put(tx.table, &key, b"bad BSON")?;
                Ok(())
            })
            .unwrap();
        let query = Query::parse(
            &doc! {"$or": [{"_id": {"$gte": 5, "$lt": 9}}, {"_id": {"$in": [11, 17, 23]}}]},
        )
        .unwrap();
        let bounds = query.identifier_bounds().unwrap().unwrap();
        let position = store.database.applied().unwrap();
        for reverse in [false, true] {
            for after in [None, Some(5), Some(7), Some(10), Some(17), Some(31)] {
                let after_key =
                    after.map(|id| crate::ordered_key::encode(&Bson::Int32(id)).unwrap());
                let actual = store
                    .transaction(&mut worker, |tx| {
                        let mut rows = Vec::new();
                        assert!(tx.visit_identifier_bounds(
                            "bounded",
                            "rows",
                            after_key.as_deref(),
                            reverse,
                            Some(&bounds),
                            |_, row| {
                                rows.push(row.get_i32("_id").unwrap());
                                Ok(true)
                            }
                        )?);
                        Ok(rows)
                    })
                    .unwrap();
                let mut expected = vec![5, 6, 7, 8, 11, 17, 23];
                expected.retain(|id| {
                    after.is_none_or(|after| if reverse { *id < after } else { *id > after })
                });
                if reverse {
                    expected.reverse();
                }
                assert_eq!(actual, expected);
            }
        }
        assert_eq!(store.database.applied().unwrap(), position);
        let point = Query::parse(&doc! {"_id": {"$in": [8, 17]}})
            .unwrap()
            .identifier_bounds()
            .unwrap()
            .unwrap();
        let mut after = None;
        let mut seen = Vec::new();
        for expected in [8, 17] {
            let previous = after.clone();
            store
                .transaction(&mut worker, |tx| {
                    assert!(!tx.visit_identifier_bounds(
                        "bounded",
                        "rows",
                        previous.as_deref(),
                        false,
                        Some(&point),
                        |key, row| {
                            seen.push(row.get_i32("_id").unwrap());
                            after = Some(key.to_vec());
                            Ok(false)
                        }
                    )?);
                    Ok(())
                })
                .unwrap();
            assert_eq!(seen.last(), Some(&expected));
        }
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.visit_identifier_bounds(
                    "bounded",
                    "rows",
                    after.as_deref(),
                    false,
                    Some(&point),
                    |_, _| { panic!("exclusive continuation must not replay a point interval") }
                )?);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn record_incarnations_survive_updates_rollback_and_restart() {
        let directory = tempfile::tempdir().unwrap();
        for legacy in [false, true] {
            let collection = if legacy { "legacy" } else { "current" };
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("identity", collection, &doc! {"_id": 1, "value": "before"})?;
                    if legacy {
                        let metadata = tx.metadata("identity", collection, false)?.unwrap();
                        let key = tx.key_for_record(&metadata, &1.into())?;
                        tx.inner.delete(tx.table, &record_generation_key(&key)?)?;
                    }
                    Ok(())
                })
                .unwrap();
            let bounds = crate::index_bounds::Bounds::all();
            let original = store
                .transaction(&mut worker, |tx| {
                    Ok(tx
                        .first_identifier_reference("identity", collection, &bounds, None, false)?
                        .unwrap()
                        .1)
                })
                .unwrap();
            assert_eq!(original.generation.is_none(), legacy);
            let query = Query::parse(&doc! {"_id": 1}).unwrap();
            let update = Update::parse(
                &Bson::Document(doc! {"$set": {"value": "after"}}),
                false,
                &[],
            )
            .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.update_next("identity", collection, None, &query, &update, false)?;
                    Ok(())
                })
                .unwrap();
            let aborted: Result<()> = store.transaction(&mut worker, |tx| {
                tx.delete("identity", collection, &Bson::Int32(1))?;
                tx.insert("identity", collection, &doc! {"_id": 1, "value": "aborted"})?;
                Err(Error::bad_value("abort replacement"))
            });
            assert!(aborted.is_err());
            drop(worker);
            drop(store);
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let position = store.database.applied().unwrap();
            let updated = store
                .transaction(&mut worker, |tx| tx.fetch_reference(&original))
                .unwrap()
                .unwrap();
            assert_eq!(updated, doc! {"_id": 1, "value": "after"});
            assert_eq!(store.database.applied().unwrap(), position);
            store
                .transaction(&mut worker, |tx| {
                    let generation = tx.collection_generation("identity", collection)?;
                    tx.delete_next("identity", collection, generation, None, &query)?;
                    tx.insert("identity", collection, &updated)?;
                    Ok(())
                })
                .unwrap();
            assert!(store
                .transaction(&mut worker, |tx| tx.fetch_reference(&original))
                .unwrap()
                .is_none());
            let current = store
                .transaction(&mut worker, |tx| {
                    Ok(tx
                        .first_identifier_reference("identity", collection, &bounds, None, false)?
                        .unwrap()
                        .1)
                })
                .unwrap();
            assert_ne!(current, original);
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.fetch_reference(&current))
                    .unwrap(),
                Some(updated)
            );
            store
                .transaction(&mut worker, |tx| tx.drop_collection("identity", collection))
                .unwrap();
            while store.reclaim_batch(&mut worker).unwrap() {}
            store
                .transaction(&mut worker, |tx| {
                    assert!(tx
                        .inner
                        .scan(
                            tx.table,
                            &[RECORD_GENERATION_KIND],
                            Some(&[RECORD_GENERATION_KIND + 1]),
                            1
                        )?
                        .is_empty());
                    Ok(())
                })
                .unwrap();
        }
    }

    fn indexed_ids(
        store: &Store,
        worker: &mut Worker,
        after: Option<&Bson>,
        reverse: bool,
    ) -> Vec<Bson> {
        let after = after.map(|id| crate::ordered_key::encode(id).unwrap());
        let position = store.database.applied().unwrap();
        let ids = store
            .transaction(worker, |tx| {
                let mut ids = Vec::new();
                assert!(tx.visit_identifier_after(
                    "indexed",
                    "rows",
                    after.as_deref(),
                    reverse,
                    |_, document| {
                        ids.push(document.get("_id").unwrap().clone());
                        Ok(true)
                    }
                )?);
                Ok(ids)
            })
            .unwrap();
        assert_eq!(store.database.applied().unwrap(), position);
        ids
    }

    #[test]
    fn identifier_tree_balances_mutations_rolls_back_and_reopens() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for start in (0..512).step_by(16) {
            store
                .transaction(&mut worker, |tx| {
                    for id in start..start + 16 {
                        tx.insert("indexed", "rows", &doc! {"_id": id})?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(
            indexed_ids(&store, &mut worker, None, false),
            (0..512).map(Bson::Int32).collect::<Vec<_>>()
        );
        for start in (0..512).step_by(32) {
            store
                .transaction(&mut worker, |tx| {
                    for id in start..(start + 32).min(512) {
                        if id % 3 != 0 {
                            assert!(tx.delete("indexed", "rows", &Bson::Int32(id))?);
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
        let expected = (0..512)
            .filter(|id| id % 3 == 0)
            .map(Bson::Int32)
            .collect::<Vec<_>>();
        assert_eq!(indexed_ids(&store, &mut worker, None, false), expected);
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.delete("indexed", "rows", &Bson::Int32(255))?;
            tx.insert("indexed", "rows", &doc! {"_id": -1})?;
            Err(Error::bad_value("abort index mutations"))
        });
        assert!(aborted.is_err());
        assert_eq!(
            indexed_ids(&store, &mut worker, None, true),
            expected.iter().rev().cloned().collect::<Vec<_>>()
        );
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            indexed_ids(&store, &mut worker, Some(&Bson::Int32(250)), false),
            expected
                .iter()
                .filter(|id| id.as_i32().unwrap() > 250)
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            indexed_ids(&store, &mut worker, Some(&Bson::Int32(250)), true),
            expected
                .iter()
                .rev()
                .filter(|id| id.as_i32().unwrap() < 250)
                .cloned()
                .collect::<Vec<_>>()
        );
        store
            .transaction(&mut worker, |tx| {
                tx.drop_collection("indexed", "rows")?;
                Ok(())
            })
            .unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.inner.scan(tx.table, &[5], Some(&[7]), 1)?.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn identifier_backfill_resumes_after_interruption_and_rollback() {
        let directory = tempfile::tempdir().unwrap();
        let namespace = ObjectId::new().bytes();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.inner
                        .insert(tx.table, &catalog_key("indexed", "rows")?, &namespace)?;
                    // Reproduce the old on-disk format without index records.
                    for id in (0..137).rev() {
                        let key = document_key(&namespace, &encode_id(&Bson::Int32(id))?);
                        tx.inner.insert(
                            tx.table,
                            &key,
                            &crate::codec::encode(&doc! {"_id": id})?,
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
            let metadata = Collection::decode(&namespace).unwrap();
            assert!(!store
                .transaction(&mut worker, |tx| tx.build_identifier_index(&metadata))
                .unwrap());
            let aborted: Result<()> = store.transaction(&mut worker, |tx| {
                tx.build_identifier_index(&metadata)?;
                Err(Error::bad_value("interrupt migration"))
            });
            assert!(aborted.is_err());
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            indexed_ids(&store, &mut worker, None, false),
            (0..137).map(Bson::Int32).collect::<Vec<_>>()
        );
        store
            .transaction(&mut worker, |tx| {
                let root = Tree::new(&mut tx.inner, tx.table, namespace, false)
                    .root()?
                    .unwrap();
                assert!(root.ready && root.after.is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn identifier_index_orders_maximum_documents_with_common_prefixes() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let overhead = crate::codec::encode(&doc! {"_id": ""}).unwrap().len();
        let prefix = "\0".repeat(MAX_BSON_BYTES - overhead - 1);
        let ids = [format!("{prefix}b"), format!("{prefix}a")];
        for id in &ids {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("indexed", "rows", &doc! {"_id": id})?;
                    Ok(())
                })
                .unwrap();
        }
        let wanted = vec![Bson::String(ids[1].clone()), Bson::String(ids[0].clone())];
        assert_eq!(indexed_ids(&store, &mut worker, None, false), wanted);
        store
            .transaction(&mut worker, |tx| {
                tx.delete("indexed", "rows", &wanted[0])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            indexed_ids(&store, &mut worker, Some(&wanted[0]), false),
            vec![wanted[1].clone()]
        );
    }
}
