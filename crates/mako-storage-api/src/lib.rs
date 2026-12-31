//! Storage boundary for the distributed STO protocol.
//!
//! Implementations own concurrency control and private transaction state. The
//! caller locks every participant before validation, logs prepared intent,
//! then installs only the authoritative decision. Independent shards and
//! replicas force each record before application. Log commitment is
//! not permission to expose a Prepare's rows. A worker and every borrowed
//! participant stay on their creating thread.
#![forbid(unsafe_code)]

use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::journal::TransactionId;
#[cfg(any(test, feature = "test-support"))]
pub mod conformance;
#[cfg(any(test, feature = "test-support"))]
pub mod model;
pub mod votes;

use std::{
    any::Any,
    marker::PhantomData,
    ops::{Bound, Deref, DerefMut},
    rc::Rc,
    sync::Arc,
};

/// Shared migration exclusion above either physical transaction backend.
pub use sto_core::protocol::range_lock;
pub use sto_core::protocol::redo::Row as RedoRow;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Conflict,
    Capacity,
    UnknownOutcome,
    CommittedFailure,
    InvalidUse,
    Fatal,
    Corruption,
    Busy,
    SnapshotTooOld,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}
impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::InvalidUse,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub type Row = (Vec<u8>, Vec<u8>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineKind {
    Model,
    Masstree,
    RocksDb,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mutation {
    Put,
    Insert,
    Remove,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionedValue {
    pub value: Option<Vec<u8>>,
    pub commit_time: CommitTime,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionedRow {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
    pub commit_time: CommitTime,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionedScan {
    pub rows: Vec<VersionedRow>,
    pub read_dependency: MakoTimestamp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckpointRow {
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
    /// Zero is bootstrap data; nonzero values are distributed application time.
    pub commit_time: CommitTime,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckpointPage {
    pub rows: Vec<CheckpointRow>,
    pub end: bool,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ParticipantReport {
    pub disposition: u32,
    pub phase: u32,
    pub commit_time: CommitTime,
    pub read_dependency: MakoTimestamp,
    pub empty: bool,
}
#[derive(Clone, Copy, Default)]
pub struct TableConfig {
    /// Stable schema ID for persistent engines. Zero allocates a test/local ID.
    pub id: u64,
}

/// Shared engine factory. `worker` constructs affine state on the calling thread.
pub trait Backend: Any + Send + Sync {
    fn kind(&self) -> EngineKind;
    fn as_any(&self) -> &dyn Any;
    fn worker(&self) -> Result<Box<dyn WorkerBackend>>;
    fn persistent(&self) -> Option<Arc<dyn PersistentApplication>> {
        None
    }
    /// Volatile reservations that can outlive a durable Complete. Persistent
    /// row reservations are checked separately on the backing application.
    fn votes_idle(&self) -> bool {
        true
    }
    /// Check a first-time Prepare against the live participant that holds its
    /// row locks, before proposing it. Decided application and authenticated
    /// retries bypass this. An engine without certificates cannot vote.
    fn check_prepare(&self, _id: TransactionId, _rows: &[RedoRow]) -> Result<()> {
        Err(Error::invalid("engine cannot vote in a persistent journal"))
    }
}
/// Common durable application image. It may back a direct transaction adapter
/// or a volatile accelerator. Application batches recover rows and protocol
/// metadata at the same exact prefix.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LogPosition {
    pub index: u64,
    pub term: u64,
}
/// On apply, an empty value with key `0xff || key` deletes `key` in
/// the same batch. The operation marker never appears in saved metadata.
pub type Metadata = Vec<(Vec<u8>, Vec<u8>)>;
/// One already decided application effect. Several consecutive effects may be
/// materialized atomically. Prepare changes protocol metadata only.
#[derive(Clone, Debug)]
pub struct ApplicationBatch {
    pub position: LogPosition,
    pub fingerprint: [u8; 32],
    pub rows: Vec<RedoRow>,
    pub metadata: Metadata,
}
impl ApplicationBatch {
    pub fn bytes(&self) -> usize {
        self.rows
            .iter()
            .fold(64usize, |n, row| {
                n.saturating_add(row.key.len())
                    .saturating_add(row.value.as_ref().map_or(0, Vec::len))
                    .saturating_add(16)
            })
            .saturating_add(self.metadata.iter().fold(0usize, |n, (key, value)| {
                n.saturating_add(key.len())
                    .saturating_add(value.len())
                    .saturating_add(16)
            }))
    }
}

/// Inclusive row cutoff and the log index of its last settings or cutoff command.
pub type HistoryMark = (MakoTimestamp, u64);
/// Native mark and its independent term and cumulative log receipt.
pub type HistoryEvidence = (HistoryMark, Option<(u64, [u8; 32])>);

pub trait PersistentApplication: Send + Sync {
    /// Opt in only if all row publication paths can force this journal first.
    fn bind_local_journal(
        &self,
        _barrier: Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>,
    ) -> Result<bool> {
        Ok(false)
    }
    fn flush_local(&self, _retire: bool) -> Result<()> {
        Err(Error::invalid("no local journal binding"))
    }
    fn property_int_value(&self, _name: &str) -> Result<Option<u64>> {
        Err(Error::invalid("storage properties unavailable"))
    }
    fn history_mark(&self) -> HistoryMark {
        (MakoTimestamp::ZERO, 0)
    }
    fn history_evidence(&self) -> Result<HistoryEvidence> {
        Ok((self.history_mark(), None))
    }
    /// True once original row reservations have been released. Check before
    /// proposing a cutoff and on a former leader before applying one.
    fn history_idle(&self) -> bool {
        false
    }
    fn history_clock(&self) -> Result<MakoTimestamp> {
        Err(Error::invalid("history clock unavailable"))
    }
    /// One ordered record. Its receipt, metadata and cutoff must recover together.
    fn apply_history(
        &self,
        _position: LogPosition,
        _fingerprint: [u8; 32],
        _cutoff: MakoTimestamp,
        _metadata: &Metadata,
    ) -> Result<()> {
        Err(Error::invalid("history cleanup unavailable"))
    }
    /// Advance native compaction to the durable mark, outside ordered
    /// application. A lagging family must retain all permitted reads.
    fn refresh_history(&self) -> Result<()> {
        Err(Error::invalid("history compaction unavailable"))
    }
    /// Hand cold memtables to RocksDB's background compaction scheduler.
    fn flush_history(&self) -> Result<()> {
        Err(Error::invalid("history flush unavailable"))
    }
    /// Relaxed historical reads. Versions are committed, but the HLC is not closed.
    fn snapshot_get(&self, _table: u16, _key: &[u8], _at: MakoTimestamp) -> Result<VersionedValue> {
        Err(Error::invalid("historical reads unavailable"))
    }
    fn snapshot_scan(
        &self,
        _table: u16,
        _lower: Bound<&[u8]>,
        _upper: Bound<&[u8]>,
        _reverse: bool,
        _limit: usize,
        _at: MakoTimestamp,
    ) -> Result<Vec<VersionedRow>> {
        Err(Error::invalid("historical scans unavailable"))
    }

    /// Immutable owner of this replica's local journal. Checkpoint installation
    /// preserves the recipient's binding, independent of the shared seed.
    fn database_id(&self) -> Result<[u8; 32]>;
    /// Path of the database whose controller and local journal this store owns.
    fn data_path(&self) -> &std::path::Path;
    /// Assign an initially unbound engine to a server before log creation.
    fn bind_creation(&self, settings: &[u8]) -> Result<()>;
    /// Only an unfinished creation may still need to create its journal.
    fn bootstrap_pending(&self) -> Result<bool>;
    /// Stable identity of pre-log data. Replicas must agree before voting or
    /// exchanging log entries. New empty databases return zero.
    fn initial_state_id(&self) -> Result<[u8; 32]> {
        Ok([0; 32])
    }
    /// Called only after the runtime establishes durable log ownership.
    fn complete_bootstrap(&self, journal: [u8; 32]) -> Result<()>;
    fn durable(&self) -> bool;
    fn bind_identity(&self, identity: &[u8]) -> Result<()>;
    fn position(&self) -> Result<LogPosition>;
    fn metadata(&self) -> Result<Metadata>;
    /// Visit a stable prefix in key order, stopping when the visitor returns
    /// false. The visitor must not re-enter the application.
    fn visit_metadata(&self, visit: &mut dyn FnMut(&[u8], &[u8]) -> bool) -> Result<()>;
    /// One saved protocol record under the current generation.
    fn metadata_value(&self, key: &[u8]) -> Result<Option<Vec<u8>>>;
    /// Stable physical IDs in the currently published durable generation.
    fn table_ids(&self) -> Result<Vec<u64>>;
    fn ensure_tables(&self, ids: &[u16]) -> Result<()>;
    /// Caller holds publication stable across all pages. Tombstones are included.
    fn page(&self, table: u16, after: Option<&[u8]>, limit: usize) -> Result<CheckpointPage>;
    /// Evidence of user rows in any family, including tombstones and
    /// prior writes whose last versions have already been compacted away.
    fn has_rows(&self) -> Result<bool>;
    /// A digest of the whole source is durable before its first page.
    fn pending_import(&self) -> Result<Option<[u8; 32]>>;
    fn begin_import(&self, digest: [u8; 32]) -> Result<()>;
    fn finish_import(&self, digest: [u8; 32]) -> Result<()>;
    /// Initial image only, before any authoritative log position is applied.
    fn bootstrap(&self, rows: &[RedoRow]) -> Result<()>;
    /// Atomic contiguous-prefix materialization. After a successful batch, every
    /// row, metadata item, replay identity and the final position recover together.
    /// An ambiguous failure must fence until recovery; it permits no log trimming.
    fn apply_batches(&self, batches: &[ApplicationBatch]) -> Result<()>;

    fn apply(
        &self,
        position: LogPosition,
        fingerprint: [u8; 32],
        rows: &[RedoRow],
        metadata: &Metadata,
    ) -> Result<()>;
    fn create_checkpoint(&self, path: &std::path::Path, position: LogPosition) -> Result<()>;
    /// Complete a private frozen copy without serializing later writes.
    fn seal_checkpoint(&self, path: &std::path::Path, position: LogPosition, fingerprint: [u8; 32]) -> Result<()>;
    /// Retain the boundary and suffix once a covering journal image is durable.
    fn compact_receipts(&self, position: LogPosition) -> Result<()>;
    /// Validate a private generation before publication. A previously selected
    /// generation may already contain a later prefix and must never regress.
    fn checkpoint_metadata(
        &self,
        path: &std::path::Path,
        position: LogPosition,
        identity: &[u8],
    ) -> Result<(LogPosition, Metadata, HistoryEvidence)>;
    fn publish_checkpoint(&self, path: &std::path::Path, position: LogPosition) -> Result<()>;
}
pub trait TableBackend: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn len(&self) -> u64;
    /// Reclaim auxiliary in-memory versions after a durable cutoff. A table
    /// with no auxiliary history has nothing to do.
    fn collect_history(&self, _cutoff: MakoTimestamp) -> Result<()> {
        Ok(())
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
/// A backend must reject foreign tables, even if their numeric IDs coincide.
/// Replay is for decided effects under the caller's publication gate; it must
/// preserve logical timestamps and tombstones and never revalidate a decision.
pub trait WorkerBackend {
    /// The caller holds the publication barrier for the entire multi-page cut.
    /// Export committed payloads, including tombstones, even behind prepare locks.
    fn checkpoint_page(
        &mut self,
        table: &Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<CheckpointPage>;
    fn create_table(&mut self, config: TableConfig) -> Result<Arc<dyn TableBackend>>;
    fn begin(&mut self) -> Result<Box<dyn LocalTransaction + '_>>;
    fn begin_participant(&mut self, term: u32) -> Result<Box<dyn ParticipantBackend + '_>>;
    fn resume_participant(&mut self) -> Result<Box<dyn ParticipantBackend + '_>>;
    fn replay(
        &mut self,
        table: &Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> Result<()>;
    fn abort(&mut self) -> Result<()>;
}
/// Loading/component transactions. Distributed applications use Participant.
/// Persistent loading must be covered by a checkpoint or the authoritative log.
pub trait LocalTransaction {
    fn get(&mut self, table: &Table, key: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, table: &Table, key: &[u8], value: &[u8]) -> Result<()>;
    fn insert(&mut self, table: &Table, key: &[u8], value: &[u8]) -> Result<bool>;
    fn remove(&mut self, table: &Table, key: &[u8]) -> Result<bool>;
    fn scan(
        &mut self,
        table: &Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>>;
    fn commit(self: Box<Self>) -> Result<()>;
    fn abort(self: Box<Self>) -> Result<()>;
}
/// Owned borrowed guard; retain releases the borrow, not locks or private writes.
/// Drop before installation aborts. An uncertain/installed outcome must fence
/// instead of rolling back. After validate, writes and returned intent are frozen.
pub trait ParticipantBackend {
    fn get(&mut self, table: &Table, key: &[u8]) -> Result<VersionedValue>;
    #[allow(clippy::too_many_arguments)]
    fn mutate(
        &mut self,
        table: &Table,
        table_id: u16,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
        lock_now: bool,
    ) -> Result<bool>;
    /// Dependencies include traversed tombstones and omitted rows, not just output.
    fn scan(
        &mut self,
        table: &Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<VersionedScan>;
    fn lock(&mut self) -> Result<()>;
    fn timestamp(&mut self) -> Result<MakoTimestamp>;
    fn validate(&mut self) -> Result<()>;
    /// The frozen writes in the order of `protocol::redo::sort`.
    fn prepared_rows(&mut self, commit_time: CommitTime) -> Result<Vec<RedoRow>>;
    /// Engines that vote in a persistent journal bind these rows to its
    /// transaction ID until the participant finishes. See `votes`.
    fn prepared_rows_for(
        &mut self,
        _id: TransactionId,
        commit_time: CommitTime,
    ) -> Result<Vec<RedoRow>> {
        self.prepared_rows(commit_time)
    }
    fn install(&mut self, timestamp: MakoTimestamp) -> Result<()>;
    fn finish(self: Box<Self>, committed: bool) -> Result<ParticipantReport>;
    fn retain(self: Box<Self>);
}

#[derive(Clone)]
pub struct Database(Arc<dyn Backend>);
impl Database {
    pub fn new(backend: impl Backend) -> Self {
        Self(Arc::new(backend))
    }
    pub fn kind(&self) -> EngineKind {
        self.0.kind()
    }
    pub fn as_any(&self) -> &dyn Any {
        self.0.as_any()
    }
    pub fn persistent(&self) -> Option<Arc<dyn PersistentApplication>> {
        self.0.persistent()
    }
    pub fn votes_idle(&self) -> bool {
        self.0.votes_idle()
    }
    pub fn check_prepare(&self, id: TransactionId, rows: &[RedoRow]) -> Result<()> {
        self.0.check_prepare(id, rows)
    }

    pub fn worker(&self) -> Result<Worker> {
        Ok(Worker {
            inner: self.0.worker()?,
            database: self.clone(),
            affine: PhantomData,
        })
    }
}
#[derive(Clone)]
pub struct Table {
    inner: Arc<dyn TableBackend>,
    database: Database,
}
impl Table {
    pub fn as_any(&self) -> &dyn Any {
        self.inner.as_any()
    }
    pub fn len(&self) -> u64 {
        self.inner.len()
    }
    pub fn collect_history(&self, cutoff: MakoTimestamp) -> Result<()> {
        self.inner.collect_history(cutoff)
    }
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
    pub fn belongs_to(&self, database: &Database) -> bool {
        Arc::ptr_eq(&self.database.0, &database.0)
    }
}
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<mako_storage_api::Worker>();
/// ```
pub struct Worker {
    inner: Box<dyn WorkerBackend>,
    database: Database,
    affine: PhantomData<Rc<()>>,
}
impl Worker {
    pub fn checkpoint_page(
        &mut self,
        table: &Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<CheckpointPage> {
        if !table.belongs_to(&self.database) {
            return Err(Error::invalid("foreign checkpoint table"));
        }
        self.inner.checkpoint_page(table, after, limit)
    }
    pub fn belongs_to(&self, database: &Database) -> bool {
        Arc::ptr_eq(&self.database.0, &database.0)
    }
    pub fn create_table(&mut self, config: TableConfig) -> Result<Table> {
        Ok(Table {
            inner: self.inner.create_table(config)?,
            database: self.database.clone(),
        })
    }
    pub fn begin(&mut self) -> Result<Box<dyn LocalTransaction + '_>> {
        self.inner.begin()
    }
    pub fn begin_participant(&mut self, term: u32) -> Result<Participant<'_>> {
        self.inner.begin_participant(term).map(Participant)
    }
    pub fn resume_participant(&mut self) -> Result<Participant<'_>> {
        self.inner.resume_participant().map(Participant)
    }
    pub fn replay(
        &mut self,
        table: &Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> Result<()> {
        if !table.belongs_to(&self.database) {
            return Err(Error::invalid("table belongs to another engine"));
        }
        self.inner.replay(table, key, value, commit_time)
    }
    pub fn abort(&mut self) -> Result<()> {
        self.inner.abort()
    }
}
pub struct Participant<'worker>(Box<dyn ParticipantBackend + 'worker>);
impl<'worker> Deref for Participant<'worker> {
    type Target = dyn ParticipantBackend + 'worker;
    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}
impl DerefMut for Participant<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.0
    }
}
impl Participant<'_> {
    pub fn retain(self) {
        self.0.retain()
    }
    pub fn finish(self, committed: bool) -> Result<ParticipantReport> {
        self.0.finish(committed)
    }
}
