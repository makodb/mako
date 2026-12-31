//! A documented subset of the Rust `rocksdb` 0.25 API over distributed Mako
//! transactions. Enable `rocksdb-engine` for opening a production database and
//! `masstree-engine` for the optional Masstree transaction adapter.
//!
//! Ordinary reads are OCC dependencies. DB point reads certify them without
//! saving a result. Writes and explicit transaction commits use logged 2PC,
//! even for an explicit transaction that only read. Snapshots select versions at a
//! retained HLC, pinning each logged shard touched. Unmanaged seeds must use
//! Mako's timestamped row format.
//!
//! As with plain RocksDB, close the database before ending the process. Finish
//! transactions and drop snapshots, iterators and all database handles first.
//! Calling `std::process::exit` with a live database can run native exit handlers
//! while RocksDB background threads still use shared state.
//! A process kill preserves every acknowledged write. By default a local
//! database writes its journal to the OS before replying. Power or kernel
//! failure can lose a suffix of recent transactions. Use
//! [`WriteOptions::set_sync`] to force this write and all its predecessors
//! to disk. Replicated groups and independent shards always force.
#![forbid(unsafe_code)]

pub mod backend;
mod batch;
mod error;
mod options;
mod replication;
#[cfg(feature = "rocksdb-engine")]
pub use mako_runtime::replication::{LearnerStatus, PromotionLimits};
#[cfg(feature = "rocksdb-engine")]
pub use mako_runtime::log::{DEFAULT_LOG_CACHE_BYTES, DEFAULT_LOG_CACHE_ENTRIES};

/// Adjust the cache shared by this process's local databases. Both limits
/// must be positive. An in-flight write can make a shrink return Busy.
#[cfg(feature = "rocksdb-engine")]
pub fn set_log_cache_limits(bytes: usize, entries: usize) -> Result<()> {
    mako_runtime::log::set_log_cache_limits(bytes, entries).map_err(runtime::convert)
}
pub use replication::{
    MembershipChange, ReplicaPeer, ReplicaStatus, ReplicaWatch, ReplicationOptions,
};
/// Verified application-recovery policy for linked replicas.
pub use sto_core::protocol::verified::replica as replica_admission;
mod snapshot;
pub use snapshot::{DBRawIterator, DBRawIteratorWithThreadMode, Snapshot, SnapshotWithThreadMode};
#[cfg(feature = "rocksdb-engine")]
mod runtime;
#[cfg(feature = "s3-sim")]
pub use runtime::group::Simulator;
#[cfg(feature = "rocksdb-engine")]
pub use runtime::group::{ApplicationOptions, DatabaseGroup, GroupOptions, StoragePlacement};

pub use batch::WriteBatch;
pub use error::{Error, ErrorKind, Result};
#[cfg(feature = "rocksdb-engine")]
pub use mako_runtime::manager::Connection as ManagerConnection;
#[cfg(feature = "rocksdb-engine")]
pub use mako_runtime::node::Config as MakoConfig;
pub use options::{
    Direction, IteratorMode, OptimisticTransactionOptions, Options, ReadOptions, WriteOptions,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    marker::PhantomData,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub use sto_core::clock::MakoTimestamp;
pub use sto_core::protocol::history::{
    HistoryLimit, HistoryOptions, HistoryStatus, HistoryWindow, DEFAULT_MAX_SNAPSHOT_AGE_SECONDS,
};
pub use sto_core::protocol::journal::{Outcome, TransactionId};
pub use sto_core::protocol::sessions::Limits as SessionLimits;
use sto_core::protocol::wire::{Bound, Row, MAX_KEY, MAX_VALUE};

pub const DEFAULT_COLUMN_FAMILY_NAME: &str = "default";
const TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_ITERATOR_ROWS: usize = 4096;
pub const MAX_ITERATOR_BYTES: usize = sto_core::limits::MAX_TRANSACTION_BYTES;
pub const MAX_BATCH_OPERATIONS: usize = 10_000;
pub const MAX_BATCH_BYTES: usize = sto_core::limits::MAX_TRANSACTION_BYTES;
/// Maximum direct RocksDB key length. Native Masstree accepts at most 1 KiB.
pub const MAX_KEY_BYTES: usize = MAX_KEY;

/// Application admission against the immutable authority captured by an
/// attempt. None denotes a backend without term fencing. The backend still fences each
/// effect against this authority; this callback is not a leadership lease.
pub type TransactionAdmission = dyn Fn(Option<u64>) -> Result<()> + Send + Sync;

#[derive(Clone, Debug)]
pub struct ColumnFamily {
    database: Arc<()>,
    table: u64,
    name: String,
}
impl ColumnFamily {
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Shared database handle. Column families are fixed by the opening schema.
#[derive(Clone)]
pub struct OptimisticTransactionDB {
    backend: Arc<dyn backend::Backend>,
    identity: Arc<()>,
    families: Arc<BTreeMap<String, ColumnFamily>>,
    pending: Arc<Mutex<BTreeSet<TransactionId>>>,
    admission: Option<Arc<TransactionAdmission>>,
}
/// DB operations are single distributed transactions.
pub type DB = OptimisticTransactionDB;

impl OptimisticTransactionDB {
    /// Share this database, column families and unresolved identities with a
    /// different application admission policy. Every transaction operation,
    /// commit and historical read checks the policy against its captured log
    /// authority. Cleanup and decision resolution remain available.
    pub fn with_transaction_admission(&self, admission: Arc<TransactionAdmission>) -> Self {
        Self {
            admission: Some(admission),
            ..self.clone()
        }
    }

    fn check_admission(&self, session: &dyn backend::Session) -> Result<()> {
        self.admission
            .as_ref()
            .map_or(Ok(()), |check| check(session.authority()))
    }
    /// Local observation, including healthy followers. Does not contact a quorum.
    pub fn replica_status(&self) -> Result<ReplicaStatus> {
        self.backend.replica_status()
    }
    pub fn watch_replica(&self) -> Result<ReplicaWatch<'_>> {
        Ok(ReplicaWatch {
            db: self,
            last: self.replica_status()?,
        })
    }
    /// Confirm fresh leader authority and an applied quorum prefix. The result
    /// is an observation, not a lease; transactions still fence every proposal.
    pub fn check_authority(&self, timeout: std::time::Duration) -> Result<ReplicaStatus> {
        if timeout.is_zero() {
            return Err(Error::invalid("zero authority deadline"));
        }
        self.backend.check_authority(timeout)
    }
    /// Replace the local promotion limits. For a shared journal use
    /// `DatabaseGroup::set_promotion_limits` on the group owner.
    #[cfg(feature = "rocksdb-engine")]
    pub fn set_promotion_limits(&self, limits: PromotionLimits) -> Result<()> {
        self.backend.set_promotion_limits(limits)
    }
    /// Compare committed membership and term before admission. Promotion
    /// waits for readiness and new-quorum confirmation within one timeout.
    /// A first add that expires before submission returns Busy. Incomplete
    /// means it may still take effect. Inspect membership before retrying.
    /// Grouped application handles cannot change shared Raft membership.
    pub fn change_membership(
        &self,
        term: u64,
        index: u64,
        change: MembershipChange,
        timeout: std::time::Duration,
    ) -> Result<ReplicaStatus> {
        if timeout.is_zero() {
            return Err(Error::invalid("zero membership deadline"));
        }
        self.backend.change_membership(term, index, change, timeout)
    }
    /// Native backing-store property. Unknown properties return None.
    pub fn property_int_value(&self, name: &str) -> Result<Option<u64>> {
        self.backend.property_int_value(name)
    }
    /// Mako extension: this handle currently has recovered coordinator authority.
    /// Open replicated followers remain available for replication while false.
    pub fn ready(&self) -> bool {
        self.backend.ready()
    }
    /// Adapter entry point, primarily for isolated contract tests. Production
    /// callers use `open`, `open_cf` or `open_config` with the native feature.
    pub fn from_backend(backend: Arc<dyn backend::Backend>) -> Result<Self> {
        let identity = Arc::new(());
        let mut families = BTreeMap::new();
        let mut tables = BTreeSet::new();
        for (name, table) in backend.column_families() {
            if name.is_empty()
                || name.contains('\0')
                || table == 0
                || !tables.insert(table)
                || families.contains_key(&name)
            {
                return Err(Error::invalid("invalid or duplicate column family"));
            }
            families.insert(
                name.clone(),
                ColumnFamily {
                    database: identity.clone(),
                    table,
                    name,
                },
            );
        }
        if !families.contains_key(DEFAULT_COLUMN_FAMILY_NAME) {
            return Err(Error::invalid("schema needs the default column family"));
        }
        Ok(Self {
            backend,
            identity,
            families: Arc::new(families),
            pending: Arc::new(Mutex::new(BTreeSet::new())),
            admission: None,
        })
    }
    pub fn cf_handle(&self, name: &str) -> Option<&ColumnFamily> {
        self.families.get(name)
    }
    pub fn transaction(&self) -> Transaction<'_, Self> {
        self.transaction_opt(
            &WriteOptions::default(),
            &OptimisticTransactionOptions::default(),
        )
    }
    pub fn transaction_opt(
        &self,
        write: &WriteOptions,
        options: &OptimisticTransactionOptions,
    ) -> Transaction<'_, Self> {
        let failure = write
            .validate()
            .and_then(|()| options.validate())
            .and_then(|()| self.backend.validate_write(write))
            .err();
        Transaction {
            db: self,
            state: RefCell::new(State {
                session: None,
                failure,
                options: write.clone(),
                transaction_options: options.clone(),
            }),
            marker: PhantomData,
        }
    }
    /// Applied limits of this database. Each group member has its own settings.
    pub fn session_limits(&self) -> Result<SessionLimits> {
        self.backend.session_limits()
    }
    /// Order a live change with the journal. Lowering a limit preserves
    /// outstanding results and permits completion of admitted work.
    pub fn set_session_limits(&self, limits: SessionLimits) -> Result<()> {
        self.backend.set_session_limits(limits)
    }
    /// Change the automatic checkpoint threshold for the entire journal.
    /// Call on the leader. An unacknowledged change may still be applied.
    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<()> {
        if limit == 0 { return Err(Error::invalid("checkpoint bytes must be positive")); }
        self.backend.set_checkpoint_bytes(limit, false)
    }
    /// Resolve an identity returned by an unknown result, including after reopening
    /// this coordinator. Success means all participants acknowledged the decision.
    /// Use the same database that issued the identity. Later requests can
    /// acknowledge delivered results. Plain DB reads have no ID to resolve.
    /// OldNumber and SessionExpired do not imply
    /// an abort and never authorize replay of the transaction body.
    pub fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        let result = self.backend.resolve(id);
        if result.is_ok()
            || matches!(&result, Err(error) if matches!(
                error.kind(), ErrorKind::OldNumber | ErrorKind::SessionExpired
            ))
        {
            self.pending
                .lock()
                .expect("pending transactions")
                .remove(&id);
        }
        result
    }
    /// Unknown commits and failed Drop cleanup observed by this handle. Persist
    /// returned IDs in the application if they must survive application restart.
    pub fn pending_transactions(&self) -> Vec<TransactionId> {
        self.pending
            .lock()
            .expect("pending transactions")
            .iter()
            .copied()
            .collect()
    }
    fn remember(&self, result: &Result<()>) {
        if let Err(error) = result {
            if error.kind() == ErrorKind::UnknownCommit {
                if let Some(id) = error.transaction_id() {
                    self.pending
                        .lock()
                        .expect("pending transactions")
                        .insert(id);
                }
            }
        }
    }
    fn table(&self, cf: Option<&ColumnFamily>) -> Result<u64> {
        let cf = cf.unwrap_or(&self.families[DEFAULT_COLUMN_FAMILY_NAME]);
        if !Arc::ptr_eq(&cf.database, &self.identity) {
            return Err(Error::invalid(
                "column family belongs to another database handle",
            ));
        }
        Ok(cf.table)
    }
    fn run<T>(
        &self,
        write: &WriteOptions,
        body: impl FnOnce(&Transaction<'_, Self>) -> Result<T>,
    ) -> Result<T> {
        let tx = self.transaction_opt(write, &OptimisticTransactionOptions::default());
        match body(&tx) {
            Ok(value) => {
                tx.commit()?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback()?;
                Err(error)
            }
        }
    }
    // Buffer the whole answer until validation and cleanup have succeeded.
    // Only this private, repeatable body may start a fresh attempt. No attempt
    // can publish a write or leave a result for pending_transactions().
    fn current_read<T>(&self, body: impl Fn(&mut dyn backend::Session) -> Result<T>) -> Result<T> {
        let deadline = Instant::now() + TIMEOUT;
        let mut delay = Duration::from_millis(1);
        loop {
            if Instant::now() >= deadline {
                return Err(Error::read_interrupted());
            }
            let result = self.backend.begin_read(deadline).and_then(|mut session| {
                let read = body(&mut *session).and_then(|value| {
                    self.check_admission(&*session)?;
                    Ok(value)
                });
                match read {
                    Ok(value) => {
                        session.commit()?;
                        Ok(value)
                    }
                    Err(error) => {
                        session.rollback()?;
                        Err(error)
                    }
                }
            });
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::read_interrupted());
            }
            match result.map_err(Error::for_read) {
                Err(e) if e.kind() == ErrorKind::TryAgain && delay < remaining => {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(25));
                }
                answer => return answer,
            }
        }
    }
    /// Read the latest committed value. Interrupted attempts may repeat
    /// within this call. A lost read has no saved result or transaction ID.
    pub fn get<K: AsRef<[u8]>>(&self, key: K) -> Result<Option<Vec<u8>>> {
        self.get_opt(key, &ReadOptions::default())
    }
    pub fn get_opt<K: AsRef<[u8]>>(
        &self,
        key: K,
        options: &ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        self.read(None, key.as_ref(), options)
    }
    pub fn get_cf<K: AsRef<[u8]>>(&self, cf: &ColumnFamily, key: K) -> Result<Option<Vec<u8>>> {
        self.get_cf_opt(cf, key, &ReadOptions::default())
    }
    pub fn get_cf_opt<K: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        options: &ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        self.read(Some(cf), key.as_ref(), options)
    }
    fn read(
        &self,
        cf: Option<&ColumnFamily>,
        key: &[u8],
        options: &ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        validate_key(key)?;
        let table = self.table(cf)?;
        if let Some(snapshot) = &options.snapshot {
            return self.snapshot_read(snapshot, |session| session.get(table, key));
        }
        self.current_read(|session| {
            self.check_admission(session)?;
            session.get(table, key)
        })
    }
    pub fn put<K: AsRef<[u8]>, V: AsRef<[u8]>>(&self, key: K, value: V) -> Result<()> {
        self.put_opt(key, value, &WriteOptions::default())
    }
    pub fn put_opt<K: AsRef<[u8]>, V: AsRef<[u8]>>(
        &self,
        key: K,
        value: V,
        options: &WriteOptions,
    ) -> Result<()> {
        self.run(options, |tx| tx.put(key, value))
    }
    pub fn put_cf<K: AsRef<[u8]>, V: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        value: V,
    ) -> Result<()> {
        self.put_cf_opt(cf, key, value, &WriteOptions::default())
    }
    pub fn put_cf_opt<K: AsRef<[u8]>, V: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        value: V,
        options: &WriteOptions,
    ) -> Result<()> {
        self.run(options, |tx| tx.put_cf(cf, key, value))
    }
    pub fn delete<K: AsRef<[u8]>>(&self, key: K) -> Result<()> {
        self.delete_opt(key, &WriteOptions::default())
    }
    pub fn delete_opt<K: AsRef<[u8]>>(&self, key: K, options: &WriteOptions) -> Result<()> {
        self.run(options, |tx| tx.delete(key))
    }
    pub fn delete_cf<K: AsRef<[u8]>>(&self, cf: &ColumnFamily, key: K) -> Result<()> {
        self.delete_cf_opt(cf, key, &WriteOptions::default())
    }
    pub fn delete_cf_opt<K: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        options: &WriteOptions,
    ) -> Result<()> {
        self.run(options, |tx| tx.delete_cf(cf, key))
    }
    /// One read time and certification for all keys. Preserve order, duplicates
    /// and missing keys. A retry repeats the whole read, and a failure applies
    /// to every key.
    pub fn multi_get<K: AsRef<[u8]>, I: IntoIterator<Item = K>>(
        &self,
        keys: I,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        // Consume application code once, even if certification must repeat.
        let owned: Vec<_> = keys.into_iter().collect();
        let keys: Vec<_> = owned.iter().map(AsRef::as_ref).collect();
        if keys.is_empty() {
            return Vec::new();
        }
        if let Err(error) = keys.iter().try_for_each(|key| validate_key(key)) {
            return vec![Err(error); keys.len()];
        }
        let table = self.families[DEFAULT_COLUMN_FAMILY_NAME].table;
        match self.current_read(|session| {
            keys.iter()
                .map(|key| {
                    self.check_admission(session)?;
                    session.get(table, key)
                })
                .collect::<Result<Vec<_>>>()
        }) {
            Ok(values) => values.into_iter().map(Ok).collect(),
            Err(error) => vec![Err(error); keys.len()],
        }
    }
    pub fn write(&self, batch: WriteBatch) -> Result<()> {
        self.write_opt(batch, &WriteOptions::default())
    }
    pub fn write_opt(&self, batch: WriteBatch, options: &WriteOptions) -> Result<()> {
        if let Some(error) = batch.error {
            return Err(error);
        }
        // Validate every handle before any backend work.
        for entry in &batch.entries {
            self.table(entry.cf.as_ref())?;
        }
        self.run(options, |tx| {
            for entry in batch.entries {
                tx.mutate(entry.cf.as_ref(), &entry.key, entry.value.as_deref())?;
            }
            Ok(())
        })
    }
    pub fn iterator(&self, mode: IteratorMode<'_>) -> DBIterator<'_> {
        self.iterator_opt(mode, ReadOptions::default())
    }
    pub fn iterator_opt(&self, mode: IteratorMode<'_>, options: ReadOptions) -> DBIterator<'_> {
        self.iterate(None, mode, options)
    }
    pub fn iterator_cf(&self, cf: &ColumnFamily, mode: IteratorMode<'_>) -> DBIterator<'_> {
        self.iterator_cf_opt(cf, ReadOptions::default(), mode)
    }
    pub fn iterator_cf_opt(
        &self,
        cf: &ColumnFamily,
        options: ReadOptions,
        mode: IteratorMode<'_>,
    ) -> DBIterator<'_> {
        self.iterate(Some(cf), mode, options)
    }
    fn iterate(
        &self,
        cf: Option<&ColumnFamily>,
        mode: IteratorMode<'_>,
        options: ReadOptions,
    ) -> DBIterator<'_> {
        if let Some(token) = options.snapshot.clone() {
            let mut iter = DBIterator::new((|| {
                let table = self.table(cf)?;
                let (lower, upper, reverse) = bounds(mode, options)?;
                let rows = self.snapshot_read(&token, |session| {
                    session.scan(table, lower, upper, reverse, MAX_ITERATOR_ROWS + 1)
                })?;
                check_iterator_rows(&rows)?;
                Ok(rows)
            })());
            iter.snapshot = Some(token);
            return iter;
        }
        DBIterator::new(self.run(&WriteOptions::default(), |tx| tx.collect(cf, mode, options)))
    }
}

struct State {
    session: Option<Box<dyn backend::Session>>,
    failure: Option<Error>,
    options: WriteOptions,
    transaction_options: OptimisticTransactionOptions,
}
/// Methods mirror the shared-reference Rust binding. Transactions are Send but
/// not Sync. Initialization is lazy; the first operation can return Busy.
///
/// ```compile_fail
/// fn require_sync<T: Sync>() {}
/// require_sync::<mako_rocksdb::Transaction<'_>>();
/// ```
pub struct Transaction<'db, D = OptimisticTransactionDB> {
    db: &'db OptimisticTransactionDB,
    state: RefCell<State>,
    marker: PhantomData<&'db D>,
}
impl Transaction<'_> {
    fn operation<T>(&self, body: impl FnOnce(&mut dyn backend::Session) -> Result<T>) -> Result<T> {
        let mut state = self.state.borrow_mut();
        if let Some(error) = &state.failure {
            return Err(error.clone());
        }
        let result = (|| {
            if state.session.is_none() {
                state.session = Some(self.db.backend.begin()?);
            }
            let session = state.session.as_deref_mut().expect("started transaction");
            self.db.check_admission(session)?;
            body(session)
        })();
        if let Err(error) = &result {
            state.failure = Some(error.clone());
            if state.session.is_none() {
                self.db.remember(&Err(error.clone()));
            }
        }
        result
    }
    /// Available after the first operation has started an attempt.
    pub fn transaction_id(&self) -> Option<TransactionId> {
        self.state.borrow().session.as_ref().map(|s| s.id())
    }
    pub fn get<K: AsRef<[u8]>>(&self, key: K) -> Result<Option<Vec<u8>>> {
        self.read(None, key.as_ref())
    }
    pub fn get_opt<K: AsRef<[u8]>>(
        &self,
        key: K,
        options: &ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        if options.snapshot.is_some() {
            return self.operation(|_| {
                Err(Error::unsupported(
                    "snapshot reads cannot join a transaction",
                ))
            });
        }
        self.get(key)
    }
    pub fn get_cf<K: AsRef<[u8]>>(&self, cf: &ColumnFamily, key: K) -> Result<Option<Vec<u8>>> {
        self.read(Some(cf), key.as_ref())
    }
    pub fn get_cf_opt<K: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        options: &ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        if options.snapshot.is_some() {
            return self.operation(|_| {
                Err(Error::unsupported(
                    "snapshot reads cannot join a transaction",
                ))
            });
        }
        self.get_cf(cf, key)
    }
    pub fn get_for_update<K: AsRef<[u8]>>(
        &self,
        key: K,
        _exclusive: bool,
    ) -> Result<Option<Vec<u8>>> {
        self.get(key)
    }
    pub fn get_for_update_cf<K: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        _exclusive: bool,
    ) -> Result<Option<Vec<u8>>> {
        self.get_cf(cf, key)
    }
    fn read(&self, cf: Option<&ColumnFamily>, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.operation(|session| {
            validate_key(key)?;
            session.get(self.db.table(cf)?, key)
        })
    }
    pub fn put<K: AsRef<[u8]>, V: AsRef<[u8]>>(&self, key: K, value: V) -> Result<()> {
        self.mutate(None, key.as_ref(), Some(value.as_ref()))
    }
    pub fn put_cf<K: AsRef<[u8]>, V: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        value: V,
    ) -> Result<()> {
        self.mutate(Some(cf), key.as_ref(), Some(value.as_ref()))
    }
    pub fn delete<K: AsRef<[u8]>>(&self, key: K) -> Result<()> {
        self.mutate(None, key.as_ref(), None)
    }
    pub fn delete_cf<K: AsRef<[u8]>>(&self, cf: &ColumnFamily, key: K) -> Result<()> {
        self.mutate(Some(cf), key.as_ref(), None)
    }
    fn mutate(&self, cf: Option<&ColumnFamily>, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.operation(|session| {
            validate_key(key)?;
            let table = self.db.table(cf)?;
            if let Some(value) = value {
                validate_value(value)?;
                session.put(table, key, value)
            } else {
                session.delete(table, key)
            }
        })
    }
    pub fn multi_get<K: AsRef<[u8]>, I: IntoIterator<Item = K>>(
        &self,
        keys: I,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        keys.into_iter().map(|key| self.get(key)).collect()
    }
    pub fn commit(self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if state.failure.is_none() {
            state.failure = state
                .session
                .as_ref()
                .and_then(|session| self.db.check_admission(&**session).err());
        }
        let result = if let Some(error) = state.failure.take() {
            match state.session.take().map(|s| s.rollback()).transpose() {
                Ok(_) => Err(error),
                Err(cleanup) => Err(cleanup),
            }
        } else {
            match state.session.take() {
                Some(session) => session.commit_with_sync(state.options.sync),
                None if state.options.sync => self.db.backend.sync_wal(),
                None => Ok(()),
            }
        };
        self.db.remember(&result);
        result
    }
    /// Discard staged work. Like the reference binding, successful rollback
    /// leaves this handle reusable; its next operation starts a new attempt.
    pub fn rollback(&self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if state.session.is_none() {
            if let Some(error) = &state.failure {
                if error.kind() == ErrorKind::UnknownCommit {
                    return Err(error.clone());
                }
            }
        }
        let result = state.session.take().map_or(Ok(()), |s| s.rollback());
        self.db.remember(&result);
        state.failure = result.as_ref().err().cloned().or_else(|| {
            state
                .options
                .validate()
                .and_then(|()| state.transaction_options.validate())
                .and_then(|()| self.db.backend.validate_write(&state.options))
                .err()
        });
        result
    }
    pub fn iterator(&self, mode: IteratorMode<'_>) -> DBIterator<'_> {
        self.iterator_opt(mode, ReadOptions::default())
    }
    pub fn iterator_opt(&self, mode: IteratorMode<'_>, options: ReadOptions) -> DBIterator<'_> {
        DBIterator::new(self.collect(None, mode, options))
    }
    pub fn iterator_cf(&self, cf: &ColumnFamily, mode: IteratorMode<'_>) -> DBIterator<'_> {
        self.iterator_cf_opt(cf, ReadOptions::default(), mode)
    }
    pub fn iterator_cf_opt(
        &self,
        cf: &ColumnFamily,
        options: ReadOptions,
        mode: IteratorMode<'_>,
    ) -> DBIterator<'_> {
        DBIterator::new(self.collect(Some(cf), mode, options))
    }
    fn collect(
        &self,
        cf: Option<&ColumnFamily>,
        mode: IteratorMode<'_>,
        options: ReadOptions,
    ) -> Result<Vec<Row>> {
        self.operation(|session| {
            if options.snapshot.is_some() {
                return Err(Error::unsupported(
                    "snapshot reads cannot join a transaction",
                ));
            }
            let table = self.db.table(cf)?;
            let (lower, upper, reverse) = bounds(mode, options)?;
            let rows = session.scan(table, lower, upper, reverse, MAX_ITERATOR_ROWS + 1)?;
            check_iterator_rows(&rows)?;
            Ok(rows)
        })
    }
}
impl<D> Drop for Transaction<'_, D> {
    fn drop(&mut self) {
        if let Some(session) = self.state.get_mut().session.take() {
            self.db.remember(&session.rollback());
        }
    }
}

pub type KVBytes = (Box<[u8]>, Box<[u8]>);
/// Eager, bounded iterator. Errors are yielded once; an error never appears as EOF.
pub struct DBIterator<'a> {
    rows: std::vec::IntoIter<Result<KVBytes>>,
    snapshot: Option<Arc<snapshot::SnapshotToken>>,
    marker: PhantomData<&'a ()>,
}
impl DBIterator<'_> {
    fn new(rows: Result<Vec<Row>>) -> Self {
        let rows = match rows {
            Ok(rows) => rows
                .into_iter()
                .map(|r| Ok((r.key.into_boxed_slice(), r.value.into_boxed_slice())))
                .collect(),
            Err(error) => vec![Err(error)],
        };
        Self {
            rows: rows.into_iter(),
            snapshot: None,
            marker: PhantomData,
        }
    }
}
impl Iterator for DBIterator<'_> {
    type Item = Result<KVBytes>;
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(token) = &self.snapshot {
            if let Err(e) = token.check() {
                self.rows = Vec::new().into_iter();
                self.snapshot = None;
                return Some(Err(e));
            }
        }
        let item = self.rows.next();
        if item.is_none() || matches!(item, Some(Err(_))) {
            self.snapshot = None;
        }
        item
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.snapshot.is_some() {
            // Expiry may replace the next row or arrive between the last
            // row and the call that would otherwise observe EOF.
            return (self.rows.len().min(1), self.rows.len().checked_add(1));
        }
        self.rows.size_hint()
    }
}
impl std::iter::FusedIterator for DBIterator<'_> {}

fn validate_key(key: &[u8]) -> Result<()> {
    if key.len() > MAX_KEY {
        Err(Error::invalid("key exceeds 1 MiB"))
    } else {
        Ok(())
    }
}
fn validate_value(value: &[u8]) -> Result<()> {
    if value.len() > MAX_VALUE {
        Err(Error::invalid("value exceeds 16 MiB"))
    } else {
        Ok(())
    }
}
fn bounds(mode: IteratorMode<'_>, options: ReadOptions) -> Result<(Bound, Bound, bool)> {
    if let Some(key) = &options.lower {
        validate_key(key)?;
    }
    if let Some(key) = &options.upper {
        validate_key(key)?;
    }
    let mut lower = options.lower.map_or(Bound::Unbounded, Bound::Included);
    let mut upper = options.upper.map_or(Bound::Unbounded, Bound::Excluded);
    let reverse = match mode {
        IteratorMode::Start => false,
        IteratorMode::End => true,
        IteratorMode::From(key, direction) => {
            validate_key(key)?;
            if direction == Direction::Forward {
                if !matches!(&lower, Bound::Included(v) if v.as_slice() >= key) {
                    lower = Bound::Included(key.to_vec());
                }
            } else if !matches!(&upper, Bound::Excluded(v) if v.as_slice() <= key) {
                upper = Bound::Included(key.to_vec());
            }
            direction == Direction::Reverse
        }
    };
    Ok((lower, upper, reverse))
}

fn check_iterator_rows(rows: &[Row]) -> Result<()> {
    if rows.len() > MAX_ITERATOR_ROWS
        || rows
            .iter()
            .map(|r| r.key.len() + r.value.len())
            .sum::<usize>()
            > MAX_ITERATOR_BYTES
    {
        return Err(Error::new(
            ErrorKind::Incomplete,
            "iterator exceeds 4096 rows or 32 MiB; use narrower bounds",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
