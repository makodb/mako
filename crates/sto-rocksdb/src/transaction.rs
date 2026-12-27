use crate::command::{encode_transaction, MutationRef};
use crate::database::{data_key, optional_u64, required_u64, table_key, version_key, GENERATION};
use crate::layout::Snapshot;
use crate::{core, Database, Error, Position, RequestId, Result, MAX_COMMAND_BYTES, MAX_KEY_BYTES};
use mako_rocksdb_store::Blobs;
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;
use sto_core::{
    AcquireContext, AcquireError, Active, CapacityError, CheckError, CleanupContext,
    CleanupDisposition, CleanupItem, CommitVersionRequirement, Conflict, ExecutionCheckContext,
    InstallContext, InstallItem, ItemInitError, LocalCommit, LockClass, LockContext,
    LockDisposition, LockIdentity, LockNamespaceId, LockRequest, LockUse, ObservationOrder,
    OpacityToken, PredicateContext, PreflightItem, PrepareError, ReleaseContext, RuntimeId,
    TObject, TransactionLock, ValidationContext, WorkerContext,
};

#[path = "catalog_transaction.rs"]
mod catalog_transaction;
use catalog_transaction::AliasState;
pub use catalog_transaction::{CatalogAdmission, CatalogAlias, CatalogWriterAdmission};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Key {
    Range,
    Row(u64, Vec<u8>),
    CatalogRange(usize),
    CatalogRow(usize, u64, Vec<u8>),
    CatalogAdmission(usize),
}
pub(crate) struct KeyMeta {
    pub generation: AtomicU64,
    held: AtomicBool,
    identity: u64,
    table: u64,
    key: Vec<u8>,
    catalogs: sto_core::catalog::Registry,
}
impl KeyMeta {
    pub fn new(
        generation: u64,
        identity: u64,
        table: u64,
        key: Vec<u8>,
        catalogs: sto_core::catalog::Registry,
    ) -> Self {
        Self {
            generation: AtomicU64::new(generation),
            held: AtomicBool::new(false),
            identity,
            table,
            key,
            catalogs,
        }
    }
}
pub(crate) struct KeyGuard {
    before: u64,
    publication: Option<sto_core::catalog::ExternalWriter>,
}
impl TransactionLock for KeyMeta {
    type Guard = KeyGuard;
    fn try_acquire(
        &self,
        _: &LockIdentity,
        _: &AcquireContext<'_>,
    ) -> std::result::Result<KeyGuard, AcquireError> {
        let publication = self.catalogs.writer(self.table, &self.key)
            .map_err(crate::catalog::acquire_error)?;
        self.held
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| AcquireError::from(Conflict::LockBusy))?;
        let publication = match publication.retain_for_atomic_batch() {
            Ok(publication) => publication,
            Err(error) => {
                self.held.store(false, Ordering::Release);
                return Err(crate::catalog::acquire_error(error));
            }
        };
        Ok(KeyGuard {
            before: self.generation.load(Ordering::Acquire),
            publication: Some(publication),
        })
    }
    fn release(&self, guard: &mut KeyGuard, disposition: LockDisposition, _: &ReleaseContext<'_>) {
        self.held.store(false, Ordering::Release);
        if let Some(publication) = guard.publication.take() {
            if matches!(disposition, LockDisposition::Indeterminate { .. }) {
                self.catalogs.fence();
                // Drop keeps uncertain metadata owned by the fenced domain.
            } else if publication.complete().is_err() {
                self.catalogs.fence();
            }
        } else {
            self.catalogs.fence();
        }
    }
}
const EXCLUSIVE: u64 = 1 << 63;
pub(crate) struct RangeState {
    pub generation: AtomicU64,
    reservations: AtomicU64,
}
impl RangeState {
    pub fn new(generation: u64) -> Self {
        Self {
            generation: AtomicU64::new(generation),
            reservations: AtomicU64::new(0),
        }
    }

    pub(crate) fn writer_reservations(&self) -> u64 {
        self.reservations.load(Ordering::Acquire)
    }
}
pub(crate) struct RangeLock {
    state: Arc<RangeState>,
    exclusive: bool,
}
impl TransactionLock for RangeLock {
    type Guard = ();
    fn try_acquire(
        &self,
        _: &LockIdentity,
        _: &AcquireContext<'_>,
    ) -> std::result::Result<(), AcquireError> {
        if self.exclusive {
            self.state
                .reservations
                .compare_exchange(0, EXCLUSIVE, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| AcquireError::from(Conflict::LockBusy))?;
        } else {
            // One reservation per owning STO worker; OwnerId's checked 16-bit
            // domain bounds this count far below EXCLUSIVE, including failed
            // contenders while a scanner holds the high bit. Fetch-add avoids
            // spurious point-writer conflicts under concurrent admission.
            let before = self.state.reservations.fetch_add(1, Ordering::AcqRel);
            if before & EXCLUSIVE != 0 {
                self.state.reservations.fetch_sub(1, Ordering::Release);
                return Err(Conflict::LockBusy.into());
            }
            if self
                .state
                .generation
                .load(Ordering::Acquire)
                .checked_add(before + 1)
                .is_none()
            {
                self.state.reservations.fetch_sub(1, Ordering::Release);
                return Err(CapacityError::VersionExhausted.into());
            }
        }
        Ok(())
    }
    fn release(&self, _: &mut (), _: LockDisposition, _: &ReleaseContext<'_>) {
        self.state.reservations.fetch_sub(
            if self.exclusive { EXCLUSIVE } else { 1 },
            Ordering::Release,
        );
    }
}
pub(crate) struct Adapter {
    pub namespace: LockNamespaceId,
    pub runtime_id: RuntimeId,
    pub lock_class: LockClass,
    pub range: Arc<RangeState>,
    pub epoch: Arc<AtomicU64>,
    pub writers: Arc<RangeLock>,
    pub scanner: Arc<RangeLock>,
}
impl Adapter {
    pub(crate) fn range_locks(range: &Arc<RangeState>) -> (Arc<RangeLock>, Arc<RangeLock>) {
        (
            Arc::new(RangeLock {
                state: Arc::clone(range),
                exclusive: false,
            }),
            Arc::new(RangeLock {
                state: Arc::clone(range),
                exclusive: true,
            }),
        )
    }
    fn identity(&self, key: u64) -> LockIdentity {
        LockIdentity::new(self.runtime_id, self.namespace, self.lock_class, key)
    }
}
pub(crate) struct Local {
    snapshot: Option<Arc<Snapshot>>,
    meta: Option<Arc<KeyMeta>>,
    value: Option<Vec<u8>>,
    version: u64,
    epoch: u64,
    scan: bool,
    snapshot_read: bool,
}
#[derive(Clone)]
pub(crate) struct Observation {
    version: u64,
    epoch: u64,
    meta: Option<Arc<KeyMeta>>,
    catalog: Option<Arc<AliasState>>,
    snapshot_read: bool,
}
impl OpacityToken for Observation {
    fn observation_order(&self) -> ObservationOrder {
        ObservationOrder::Unordered
    }
}
pub(crate) enum Intent {
    Row {
        value: Option<Vec<u8>>,
        generation: u64,
    },
    WriteRange,
}
pub(crate) enum Held {
    None,
    Key(LockUse<KeyMeta>),
    Range(LockUse<RangeLock>),
}
impl TObject for Adapter {
    type Key = Key;
    type Local = Local;
    type Observation = Observation;
    type Predicate = Observation;
    type Intent = Intent;
    type Prepared = Held;
    fn commit_version_requirement(&self) -> CommitVersionRequirement {
        CommitVersionRequirement::AdapterLocal
    }
    fn new_local(&self, _: &Key) -> std::result::Result<Local, ItemInitError> {
        Ok(Local {
            snapshot: None,
            meta: None,
            value: None,
            version: 0,
            epoch: 0,
            scan: false,
            snapshot_read: false,
        })
    }
    fn lock(
        &self,
        key: &Key,
        mut item: PreflightItem<'_, Self>,
        cx: &mut LockContext<'_>,
    ) -> std::result::Result<Held, PrepareError> {
        if item.local().epoch != self.epoch.load(Ordering::Acquire) {
            return Err(Conflict::ReadValidation.into());
        }
        // Snapshot readers serialize at begin(), when the committed native
        // snapshot was acquired under the apply gate. They cannot stage writes.
        if item.local().snapshot_read {
            debug_assert!(item.intent().is_none());
            return Ok(Held::None);
        }
        match key {
            Key::Range => {
                if item.intent().is_some()
                    && self.range.generation.load(Ordering::Acquire) == u64::MAX
                {
                    return Err(CapacityError::VersionExhausted.into());
                }
                if item.local().scan {
                    Ok(Held::Range(cx.try_lock(LockRequest::new(
                        self.identity(1),
                        Arc::clone(&self.scanner),
                    ))?))
                } else if item.intent().is_some() {
                    Ok(Held::Range(cx.try_lock(LockRequest::new(
                        self.identity(2),
                        Arc::clone(&self.writers),
                    ))?))
                } else {
                    Ok(Held::None)
                }
            }
            Key::Row(_, _) | Key::CatalogRow(_, _, _) if item.intent().is_some() => {
                let meta = item
                    .local()
                    .meta
                    .as_ref()
                    .expect("initialized row metadata");
                let lock = cx.try_lock(LockRequest::new(
                    self.identity(meta.identity),
                    Arc::clone(meta),
                ))?;
                let next = item
                    .local()
                    .version
                    .checked_add(1)
                    .ok_or(CapacityError::VersionExhausted)?;
                if let Some(Intent::Row { generation, .. }) = item.intent_mut() {
                    *generation = next;
                }
                Ok(Held::Key(lock))
            }
            Key::CatalogRange(_) => {
                let alias = match item.observation() {
                    sto_core::ObservationRef::Predicate(observed)
                    | sto_core::ObservationRef::Read(observed)
                    | sto_core::ObservationRef::UpgradedPredicate(observed) => {
                        observed.catalog.as_ref()
                    }
                    _ => None,
                };
                if alias.is_some_and(|alias| alias.writable()) {
                    Ok(Held::Range(cx.try_lock(LockRequest::new(
                        self.identity(1),
                        Arc::clone(&self.scanner),
                    ))?))
                } else {
                    Ok(Held::None)
                }
            }
            _ => Ok(Held::None),
        }
    }
    fn revalidate_read(
        &self,
        key: &Key,
        observed: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> std::result::Result<(), CheckError> {
        if matches!(key, Key::CatalogAdmission(_)) {
            self.validate_catalog_admission(observed, false)
        } else { self.validate_unlocked(observed) }
    }
    fn revalidate_predicate(
        &self,
        key: &Key,
        observed: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> std::result::Result<ObservationOrder, CheckError> {
        if matches!(key, Key::CatalogAdmission(_)) {
            self.validate_catalog_admission(observed, false)?;
        } else { self.validate_unlocked(observed)?; }
        Ok(ObservationOrder::Unordered)
    }
    fn check_predicate(
        &self,
        key: &Key,
        observed: &Observation,
        held: &Held,
        cx: &PredicateContext<'_>,
    ) -> std::result::Result<Observation, CheckError> {
        if matches!(key, Key::CatalogAdmission(_)) {
            self.validate_catalog_admission(observed, true)?;
            return Ok(observed.clone());
        }
        if observed.catalog.is_some() {
            if observed.catalog.as_ref().is_some_and(|alias| alias.writable()) {
                let Held::Range(token) = held else {
                    return Err(sto_core::AdapterFault::invariant(
                        sto_core::AdapterPhase::Validation,
                    ).into());
                };
                cx.guard(token)?;
            }
            self.validate_catalog_range(observed, true)?;
            return Ok(observed.clone());
        }
        if let Held::Range(token) = held {
            cx.guard(token)?;
        }
        if observed.epoch != self.epoch.load(Ordering::Acquire)
            || (!observed.snapshot_read
                && self.range.generation.load(Ordering::Acquire) != observed.version)
        {
            return Err(Conflict::PredicateValidation.into());
        }
        Ok(Observation {
            version: observed.version,
            epoch: observed.epoch,
            meta: None,
            catalog: None,
            snapshot_read: observed.snapshot_read,
        })
    }
    fn check(
        &self,
        key: &Key,
        observed: &Observation,
        held: &Held,
        cx: &ValidationContext<'_>,
    ) -> std::result::Result<(), CheckError> {
        if matches!(key, Key::CatalogAdmission(_)) {
            return self.validate_catalog_admission(observed, true);
        }
        if let Some(alias) = &observed.catalog {
            alias.check_lifetime()?;
            if !alias.writable() {
                return Ok(());
            }
            if observed.meta.is_none() {
                let Held::Range(token) = held else {
                    return Err(sto_core::AdapterFault::invariant(
                        sto_core::AdapterPhase::Validation,
                    ).into());
                };
                cx.guard(token)?;
                return self.validate_catalog_range(observed, true);
            }
        }
        if observed.epoch != self.epoch.load(Ordering::Acquire) {
            return Err(Conflict::ReadValidation.into());
        }
        match (&observed.meta, held) {
            (Some(meta), Held::Key(token)) => {
                let guard = cx.guard(token)?;
                if guard.before != observed.version
                    || meta.generation.load(Ordering::Acquire) != observed.version
                {
                    return Err(Conflict::ReadValidation.into());
                }
                Ok(())
            }
            (None, Held::Range(token)) => {
                cx.guard(token)?;
                if self.range.generation.load(Ordering::Acquire) != observed.version {
                    return Err(Conflict::PredicateValidation.into());
                }
                Ok(())
            }
            _ => self.validate_unlocked(observed),
        }
    }
    fn install(
        &self,
        _: &Key,
        mut item: InstallItem<'_, Self>,
        _: &mut Held,
        _: &mut InstallContext<'_>,
    ) {
        if let Intent::Row { generation, .. } = item.intent() {
            let generation = *generation;
            // No storage I/O: the whole native batch has already succeeded.
            // Publication remains monotone even if a later replica apply ran.
            if let Some(meta) = &item.local_mut().meta {
                meta.generation.fetch_max(generation, Ordering::Release);
            }
        }
    }
    fn cleanup(
        &self,
        _: &Key,
        mut item: CleanupItem<'_, Self>,
        _: Option<&mut Held>,
        _: CleanupDisposition,
        _: &mut CleanupContext<'_>,
    ) {
        item.take_remaining_intent();
        item.local_mut().snapshot = None;
        item.local_mut().value = None;
        item.local_mut().meta = None;
    }
}
impl Adapter {
    fn validate_unlocked(&self, observed: &Observation) -> std::result::Result<(), CheckError> {
        if let Some(alias) = &observed.catalog {
            alias.check_lifetime()?;
            if !alias.writable() {
                return Ok(());
            }
            if observed.meta.is_none() {
                return self.validate_catalog_range(observed, false);
            }
        }
        let valid = observed.epoch == self.epoch.load(Ordering::Acquire)
            && if observed.snapshot_read {
                true
            } else if let Some(meta) = &observed.meta {
                !meta.held.load(Ordering::Acquire)
                    && meta.generation.load(Ordering::Acquire) == observed.version
                    && !meta.held.load(Ordering::Acquire)
            } else {
                self.range.reservations.load(Ordering::Acquire) == 0
                    && self.range.generation.load(Ordering::Acquire) == observed.version
            };
        if valid {
            Ok(())
        } else {
            Err(Conflict::ReadValidation.into())
        }
    }
}

pub struct Worker {
    pub(crate) db: Arc<Database>,
    pub(crate) core: WorkerContext,
}
impl Worker {
    pub fn begin(&mut self) -> Result<Transaction<'_>> {
        self.begin_mode(false)
    }

    /// Read the committed snapshot acquired at this call. Concurrent commits
    /// cannot change point reads or scan membership, and do not force retries.
    /// All mutation methods reject and poison this transaction. Certification
    /// still checks database health and snapshot-install epoch; completion
    /// returns the snapshot's applied position and never submits a command.
    /// Use `begin()` for transactions that certify against current versions.
    pub fn begin_snapshot_read(&mut self) -> Result<Transaction<'_>> {
        self.begin_mode(true)
    }

    fn begin_mode(&mut self, snapshot_read: bool) -> Result<Transaction<'_>> {
        let (snapshot, position, epoch) = self.db.snapshot()?;
        let data_generation = required_u64(snapshot.get(GENERATION)?, "snapshot generation")?;
        let txn = self.core.begin().map_err(core)?;
        Ok(Transaction {
            db: Arc::clone(&self.db),
            core: txn,
            snapshot,
            position,
            epoch,
            data_generation,
            writes: false,
            failed: false,
            snapshot_read,
            read_snapshot: None,
            owned_read_view: None,
            range_dependency: None,
            catalog_range_dependencies: BTreeMap::new(),
            catalogs: Vec::new(),
            #[cfg(test)]
            range_dependency_scans: 0,
            #[cfg(test)]
            scan_intent_visits: 0,
        })
    }
}
/// Metadata for certifying this transaction's retained immutable snapshot.
/// This is evidence for the distributed read-view protocol, not a certificate
/// that other participants captured the same view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadViewFacts {
    pub captured_generation: u64,
    pub current_generation: u64,
    pub captured_epoch: u64,
    pub current_epoch: u64,
    pub writers: u64,
}

/// A committed read view that can outlive its worker and be used by later
/// read-only transactions from the same database generation.
#[derive(Clone)]
pub struct ReadSnapshot {
    db: Arc<Database>,
    snapshot: Arc<Snapshot>,
    position: Position,
    epoch: u64,
}

impl Database {
    /// Retain the applied view and read an application marker from the same
    /// snapshot. State machines can index this view without checking out a
    /// transaction worker or racing a subsequent apply. Access to retained
    /// data still goes through a read-only transaction in the same epoch.
    pub fn capture_read_snapshot(
        self: &Arc<Self>,
        table: u64,
        marker: &[u8],
    ) -> Result<(ReadSnapshot, Position, Option<Vec<u8>>)> {
        if marker.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        let (snapshot, position, epoch) = self.snapshot()?;
        if snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        let value = snapshot.get(&data_key(table, marker))?;
        let view = ReadSnapshot {
            db: Arc::clone(self),
            snapshot,
            position,
            epoch,
        };
        Ok((view, position, value))
    }
}

pub struct Transaction<'worker> {
    db: Arc<Database>,
    core: sto_core::Transaction<'worker, Active>,
    snapshot: Arc<Snapshot>,
    position: Position,
    epoch: u64,
    data_generation: u64,
    writes: bool,
    failed: bool,
    snapshot_read: bool,
    read_snapshot: Option<ReadSnapshot>,
    owned_read_view: Option<Arc<crate::OwnedReadView>>,
    range_dependency: Option<RangeDependency>,
    // Each alias owns a different immutable snapshot, even for the same scope.
    // Keep at most one timestamp range per bounded catalog binding.
    catalog_range_dependencies: BTreeMap<usize, RangeDependency>,
    catalogs: Vec<CatalogAlias>,
    #[cfg(test)]
    range_dependency_scans: usize,
    #[cfg(test)]
    scan_intent_visits: usize,
}

// The immutable snapshot fixes every timestamp in this range. Its maximum is
// conservative evidence for any contained range, including tombstones and rows
// omitted by a scan limit. Retain only one range to bound transaction memory.
struct RangeDependency {
    table: u64,
    lower: Vec<u8>,
    upper: Option<Vec<u8>>,
    timestamp: MakoTimestamp,
}
impl RangeDependency {
    fn covers(&self, table: u64, lower: &[u8], upper: Option<&[u8]>) -> bool {
        self.table == table
            && lower >= self.lower.as_slice()
            && match (&self.upper, upper) {
                (None, _) => true,
                (Some(cached), Some(requested)) => requested <= cached.as_slice(),
                (Some(_), None) => false,
            }
    }
}
impl<'worker> Transaction<'worker> {
    pub fn position(&self) -> Position {
        self.position
    }
    /// Export the original immutable base before staging writes. This retains
    /// neither STO items nor the worker. It supplies no distributed authority
    /// and does not include this transaction's later private/committed effects.
    pub fn export_read_view(&mut self) -> Result<Arc<crate::OwnedReadView>> {
        self.check_read_view_lifetime()?;
        if let Some(view) = &self.owned_read_view {
            return Ok(Arc::clone(view));
        }
        let view = crate::OwnedReadView::new(
            Arc::clone(&self.db),
            Arc::clone(&self.snapshot),
            self.position,
            self.epoch,
            self.data_generation,
        )?;
        self.owned_read_view = Some(Arc::clone(&view));
        Ok(view)
    }
    /// Observe pending writers before the current generation, then check the
    /// epoch. Reversing the first two loads could accept an old generation
    /// together with zero writers observed after concurrent installation.
    /// The configured physical table set must be fixed while the view is used.
    pub fn read_view_facts(&self) -> Result<ReadViewFacts> {
        self.read_view_facts_inner(|| {})
    }
    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn read_view_facts_after_reservations(
        &self,
        after_reservations: impl FnOnce(),
    ) -> Result<ReadViewFacts> {
        self.read_view_facts_inner(after_reservations)
    }
    fn read_view_facts_inner(&self, after_reservations: impl FnOnce()) -> Result<ReadViewFacts> {
        if self.failed || self.writes {
            return Err(Error::InvalidState(
                "read view requires an unmodified live transaction",
            ));
        }
        self.db.ensure_serving()?;
        let writers = self.db.range.reservations.load(Ordering::Acquire);
        after_reservations();
        let current_generation = self.db.range.generation.load(Ordering::Acquire);
        let current_epoch = self.db.epoch.load(Ordering::Acquire);
        self.db.ensure_serving()?;
        Ok(ReadViewFacts {
            captured_generation: self.data_generation,
            current_generation,
            captured_epoch: self.epoch,
            current_epoch,
            writers,
        })
    }

    pub fn capture_read_snapshot(&mut self) -> Result<ReadSnapshot> {
        if self.failed || !self.snapshot_read || self.writes {
            self.failed = true;
            return Err(Error::InvalidState(
                "retained snapshots require a read-only transaction",
            ));
        }
        Ok(self.read_snapshot.clone().unwrap_or_else(|| ReadSnapshot {
            db: Arc::clone(&self.db),
            snapshot: Arc::clone(&self.snapshot),
            position: self.position,
            epoch: self.epoch,
        }))
    }

    /// Select the view for get_read_only and visit_read_only. Ordinary get/scan
    /// still observe this transaction's begin position, allowing callers to
    /// validate current metadata while consuming a retained data cursor.
    /// Each bound catalog alias continues to use its own immutable view.
    /// The returned prior selection supports nested readers and restoration.
    pub fn replace_read_snapshot(
        &mut self,
        selected: Option<ReadSnapshot>,
    ) -> Result<Option<ReadSnapshot>> {
        let result = (|| {
            if !self.snapshot_read || self.writes {
                return Err(Error::InvalidState(
                    "retained snapshots require a read-only transaction",
                ));
            }
            if let Some(snapshot) = &selected {
                self.db.ensure_serving()?;
                if !Arc::ptr_eq(&snapshot.db, &self.db)
                    || snapshot.epoch != self.epoch
                    || snapshot.position.index > self.position.index
                    // Distributed batches without a Raft prefix can publish
                    // rows without advancing the applied log position.
                    || (self.db.distributed
                        && required_u64(snapshot.snapshot.get(GENERATION)?, "snapshot generation")?
                            > self.data_generation)
                {
                    return Err(Error::InvalidState(
                        "retained snapshot belongs to a different read history",
                    ));
                }
            }
            Ok(std::mem::replace(&mut self.read_snapshot, selected))
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn has_read_snapshot(&self) -> bool {
        self.read_snapshot.is_some()
    }

    fn streaming_snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(
            self.read_snapshot
                .as_ref()
                .map_or(&self.snapshot, |view| &view.snapshot),
        )
    }
    fn ensure_row(&mut self, table: u64, key: &[u8]) -> Result<Key> {
        let result = self.load_row(table, key);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn load_row(&mut self, table: u64, key: &[u8]) -> Result<Key> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        if key.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        let logical = Key::Row(table, key.to_vec());
        let loaded = self
            .core
            .with_item(&self.db.resource, logical.clone(), |item| {
                Ok(item.local().snapshot.is_some())
            })
            .map_err(core)?;
        if loaded {
            return Ok(logical);
        }
        if self.snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        let value = self.snapshot.get(&data_key(table, key))?;
        let version = optional_u64(
            self.snapshot.get(&version_key(table, key))?,
            "snapshot version",
        )?;
        if value.is_some() && version == 0 {
            return Err(Error::Corruption(
                "live row has no durable generation".into(),
            ));
        }
        let meta = self.db.key_meta(&logical)?;
        self.core
            .with_item(&self.db.resource, logical.clone(), |item| {
                item.add_read(Observation {
                    version,
                    epoch: self.epoch,
                    meta: Some(Arc::clone(&meta)),
                    catalog: None,
                    snapshot_read: self.snapshot_read,
                })?;
                *item.local_mut() = Local {
                    snapshot: Some(Arc::clone(&self.snapshot)),
                    meta: Some(meta),
                    value,
                    version,
                    epoch: self.epoch,
                    scan: false,
                    snapshot_read: self.snapshot_read,
                };
                Ok(())
            })
            .map_err(core)?;
        Ok(logical)
    }
    fn range(&mut self, scan: bool, write: bool) -> Result<()> {
        let generation = self.data_generation;
        self.core
            .with_item(&self.db.resource, Key::Range, |item| {
                if item.local().snapshot.is_none() {
                    *item.local_mut() = Local {
                        snapshot: Some(Arc::clone(&self.snapshot)),
                        meta: None,
                        value: None,
                        version: generation,
                        epoch: self.epoch,
                        scan: false,
                        snapshot_read: self.snapshot_read,
                    };
                }
                // Catalog scans can already require this physical scanner
                // without observing the legacy global-generation predicate.
                if scan && matches!(item.observation(), sto_core::ObservationRef::Unobserved) {
                    item.set_predicate(Observation {
                        version: generation,
                        epoch: self.epoch,
                        meta: None,
                        catalog: None,
                        snapshot_read: self.snapshot_read,
                    })?;
                    item.local_mut().scan = true;
                }
                if write {
                    item.add_write(Intent::WriteRange)?;
                }
                Ok(())
            })
            .map_err(core)
    }
    pub fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let logical = self.ensure_row(table, key)?;
        self.core
            .with_item(&self.db.resource, logical, |item| {
                Ok(match item.intent() {
                    Some(Intent::Row { value, .. }) => value.clone(),
                    _ => item.local().value.clone(),
                })
            })
            .map_err(core)
    }
    /// Logical time comes from the same snapshot as the STO observation.
    pub fn distributed_time(&mut self, table: u64, key: &[u8]) -> Result<CommitTime> {
        self.db.ensure_distributed()?;
        self.ensure_row(table, key)?;
        crate::distributed::decode_time(
            self.snapshot
                .get(&crate::distributed::time_key(table, key))?,
        )
    }
    /// Conservative predicate dependency includes tombstones and omitted rows.
    /// A containing range from this same immutable snapshot may supply the
    /// maximum. The ordinary predicate must still pass commit certification.
    pub fn distributed_range_dependency(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
    ) -> Result<MakoTimestamp> {
        self.db.ensure_distributed()?;
        self.range(true, false)?;
        if let Some(cached) = &self.range_dependency {
            if cached.covers(table, start, end) {
                return Ok(cached.timestamp);
            }
        }
        let lower = start.to_vec();
        let upper = end.map(<[u8]>::to_vec);
        let start = crate::distributed::time_key(table, start);
        let end = end
            .map(|key| crate::distributed::time_key(table, key))
            .unwrap_or_else(|| {
                if table == u64::MAX {
                    vec![0, 10]
                } else {
                    crate::distributed::time_key(table + 1, b"")
                }
            });
        let mut dependency = MakoTimestamp::ZERO;
        let mut failure = None;
        #[cfg(test)]
        {
            self.range_dependency_scans += 1;
        }
        self.snapshot
            .scan(&start, Some(&end), false, usize::MAX, &mut |_, value| {
                match crate::distributed::decode_time(Some(value.to_vec())) {
                    Ok(time) => dependency = dependency.max(time.timestamp()),
                    Err(error) => {
                        failure = Some(error);
                        return Ok(false);
                    }
                }
                Ok(true)
            })?;
        if let Some(error) = failure {
            self.failed = true;
            return Err(error);
        }
        self.range_dependency = Some(RangeDependency {
            table,
            lower,
            upper,
            timestamp: dependency,
        });
        Ok(dependency)
    }
    pub fn exists(&mut self, table: u64, key: &[u8]) -> Result<bool> {
        let logical = self.ensure_row(table, key)?;
        self.core
            .with_item(&self.db.resource, logical, |item| {
                Ok(match item.intent() {
                    Some(Intent::Row { value, .. }) => value.is_some(),
                    _ => item.local().value.is_some(),
                })
            })
            .map_err(core)
    }
    pub fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        if value.len() > MAX_COMMAND_BYTES {
            self.failed = true;
            return Err(Error::TooLarge);
        }
        self.write(table, key, Some(value.to_vec()))
    }
    pub fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.write(table, key, None)
    }
    pub fn insert(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.check_legacy_catalog_write(table, key)?;
        if self.exists(table, key)? {
            self.failed = true;
            return Err(Error::AlreadyExists);
        }
        self.put(table, key, value)
    }
    fn write(&mut self, table: u64, key: &[u8], value: Option<Vec<u8>>) -> Result<()> {
        self.require_writable()?;
        self.check_legacy_catalog_write(table, key)?;
        self.write_authorized(table, key, value)
    }
    fn require_writable(&mut self) -> Result<()> {
        if self.snapshot_read {
            self.failed = true;
            return Err(Error::InvalidState("snapshot transaction is read-only"));
        }
        Ok(())
    }
    /// Wrappers must call this before reading a prior value for an ordinary
    /// mutation. Native writes repeat the check, including no-op insert paths.
    pub fn check_legacy_catalog_write(&self, table: u64, key: &[u8]) -> Result<()> {
        if self.catalogs.iter().any(|alias| {
            alias.0.reserves_scope() && alias.0.contains(table, key)
        }) {
            return Err(Error::InvalidState(
                "legacy write overlaps a catalog writer reservation",
            ));
        }
        Ok(())
    }
    fn write_authorized(&mut self, table: u64, key: &[u8], value: Option<Vec<u8>>) -> Result<()> {
        let logical = self.ensure_row(table, key)?;
        if let Err(error) = self.range(false, true) {
            self.failed = true;
            return Err(error);
        }
        self.core
            .with_item(&self.db.resource, logical, |item| {
                item.add_write(Intent::Row {
                    value,
                    generation: 0,
                })
            })
            .map_err(core)?;
        self.writes = true;
        Ok(())
    }
    pub fn scan(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.scan_impl(table, start, end, limit, false)
    }
    /// Read one snapshot value without retaining it in the transaction's row
    /// set. As with streaming scans, a global range observation certifies the
    /// snapshot and the transaction must not contain staged writes.
    pub fn get_read_only(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let result = (|| {
            if self.failed || self.writes {
                return Err(Error::InvalidState(
                    "snapshot read requires no staged writes",
                ));
            }
            if key.len() > MAX_KEY_BYTES {
                return Err(Error::TooLarge);
            }
            let snapshot = self.streaming_snapshot();
            if snapshot.get(&table_key(table))?.is_none() {
                return Err(Error::UnknownTable(table));
            }
            self.range(true, false)?;
            snapshot.get(&data_key(table, key)).map_err(Into::into)
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Stream `[start, end)` in either direction without retaining values. The transaction
    /// must have no staged writes; ordinary scans merge those writes instead.
    /// The callback can stop early by returning false. Range validation still
    /// detects phantoms, including when no rows were visited.
    pub fn visit_read_only(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        let result = (|| {
            if self.failed || self.writes {
                return Err(Error::InvalidState(
                    "streaming scan requires no staged writes",
                ));
            }
            if start.len() > MAX_KEY_BYTES || end.is_some_and(|end| end.len() > MAX_KEY_BYTES) {
                return Err(Error::TooLarge);
            }
            let snapshot = self.streaming_snapshot();
            if snapshot.get(&table_key(table))?.is_none() {
                return Err(Error::UnknownTable(table));
            }
            self.range(true, false)?;
            if end.is_some_and(|end| end <= start) {
                return Ok(());
            }
            let from = data_key(table, start);
            let to = end.map(|end| data_key(table, end)).unwrap_or_else(|| {
                if table == u64::MAX {
                    vec![2]
                } else {
                    data_key(table + 1, b"")
                }
            });
            snapshot.scan(&from, Some(&to), reverse, usize::MAX, &mut |key, value| {
                Ok(visitor(&key[9..], value))
            })?;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn reverse_scan(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.scan_impl(table, start, end, limit, true)
    }
    fn scan_impl(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
        reverse: bool,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let result = self.scan_inner(table, start, end, limit, reverse);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn scan_inner(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
        reverse: bool,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        // Inclusive upper and exclusive lower bounds normalize to key + NUL.
        // That sentinel may be one byte longer than a valid stored key.
        if start.len() > MAX_KEY_BYTES + 1 || end.is_some_and(|end| end.len() > MAX_KEY_BYTES + 1) {
            return Err(Error::TooLarge);
        }
        if self.snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        self.range(true, false)?;
        if limit == 0 || end.is_some_and(|end| end <= start) {
            return Ok(Vec::new());
        }
        // This is a disposable merge index of core-owned intents, never another
        // transaction write set. Reads and mutations remain solely in STO.
        let mut staged = BTreeMap::new();
        // Only write() can install a row intent. A read-only scan must not
        // walk every previously observed point to discover an empty write set.
        if self.writes {
            #[cfg(test)]
            let mut visits = 0;
            self.core
                .visit_items(&self.db.resource, |item| {
                    #[cfg(test)]
                    {
                        visits += 1;
                    }
                    if let (Key::Row(item_table, key), Some(Intent::Row { value, .. })) =
                        (item.key, item.intent)
                    {
                        if *item_table == table
                            && key.as_slice() >= start
                            && end.is_none_or(|end| key.as_slice() < end)
                        {
                            staged.insert(key.clone(), value.clone());
                        }
                    }
                })
                .map_err(core)?;
            #[cfg(test)]
            {
                self.scan_intent_visits += visits;
            }
        }
        let from = data_key(table, start);
        let to = end.map(|end| data_key(table, end)).unwrap_or_else(|| {
            if table == u64::MAX {
                vec![2]
            } else {
                data_key(table + 1, b"")
            }
        });
        let mut rows = BTreeMap::new();
        let mut bytes = 0usize;
        let mut too_large = false;
        self.snapshot
            .scan(&from, Some(&to), reverse, usize::MAX, &mut |key, value| {
                let key = &key[9..];
                if !staged.contains_key(key) {
                    bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                    if bytes > MAX_COMMAND_BYTES {
                        too_large = true;
                        return Ok(false);
                    }
                    rows.insert(key.to_vec(), value.to_vec());
                }
                // At most limit unstaged rows are needed; staged values can only
                // displace these, while tombstones have already been filtered.
                Ok(rows.len() < limit)
            })?;
        if too_large {
            return Err(Error::TooLarge);
        }
        for (key, value) in staged {
            if let Some(value) = value {
                rows.insert(key, value);
            }
        }
        let rows: Vec<_> = if reverse {
            rows.into_iter().rev().take(limit).collect()
        } else {
            rows.into_iter().take(limit).collect()
        };
        if rows
            .iter()
            .try_fold(0usize, |bytes, (key, value)| {
                bytes.checked_add(key.len())?.checked_add(value.len())
            })
            .is_none_or(|bytes| bytes > MAX_COMMAND_BYTES)
        {
            return Err(Error::TooLarge);
        }
        Ok(rows)
    }
    /// Check that a retained read can be sealed without consulting later row
    /// versions. The distributed coordinator already certified the common cut.
    /// Storage replacement and failed/private-write attempts are still refused.
    pub fn check_read_view_lifetime(&self) -> Result<()> {
        let facts = self.read_view_facts()?;
        if facts.captured_epoch != facts.current_epoch {
            return Err(Error::Conflict);
        }
        if self.db.runtime.health() != sto_core::RuntimeHealth::Healthy {
            return Err(Error::Fenced);
        }
        Ok(())
    }
    /// Release only the read bookkeeping after an external read-only decision.
    /// No physical write or OCC publication occurs. Check the authoritative
    /// core write set as well as this adapter's mutation flag before discarding
    /// the items; cleanup failures cannot become successful completion.
    pub fn release_read_view(self) -> Result<()> {
        self.check_read_view_sealable()?;
        let mut retained = self.core.into_local_commit();
        if retained.has_writes() {
            return Err(Error::InvalidState("read view has private writes"));
        }
        retained.abort().map_err(core)?;
        self.db.ensure_serving()?;
        if self.db.runtime.health() != sto_core::RuntimeHealth::Healthy {
            self.db.fence();
            return Err(Error::Fenced);
        }
        Ok(())
    }
    /// Check before a wrapper freezes its collecting phase. A rejected pending
    /// upgrade must remain available for exact cancellation or confirmation.
    pub fn check_read_view_sealable(&self) -> Result<()> {
        self.check_read_view_lifetime()?;
        if self.catalogs.iter().any(CatalogAlias::is_writer_pending) {
            return Err(Error::InvalidState("catalog writer admission is pending"));
        }
        Ok(())
    }

    pub fn rollback(self) {
        self.core.abort();
    }
    pub fn prepare(self, request: RequestId) -> Result<Prepared<'worker>> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        self.db.ensure_serving()?;
        let mut retained = self.core.into_local_commit();
        retained.lock_writes().map_err(commit_error)?;
        Ok(Prepared {
            db: self.db,
            core: retained,
            request,
            position: self.position,
            read_only: !self.writes,
            bytes: None,
            command_hash: None,
            submitted: false,
            certified: false,
        })
    }
}
pub struct Prepared<'worker> {
    db: Arc<Database>,
    core: LocalCommit<'worker>,
    request: RequestId,
    position: Position,
    read_only: bool,
    bytes: Option<Vec<u8>>,
    submitted: bool,
    certified: bool,
    command_hash: Option<[u8; 32]>,
}
impl Prepared<'_> {
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
    /// The service holds its short certification/proposal gate across this call
    /// and local Raft admission, but never across quorum or application waiting.
    pub fn certify(&mut self) -> Result<()> {
        self.certify_with_limit(MAX_COMMAND_BYTES)
    }
    /// Use the replication redo budget for auxiliary rows such as an oplog.
    /// The returned bytes must be applied with `apply_replication_frame`.
    pub fn certify_replicated(&mut self) -> Result<()> {
        self.certify_with_limit(crate::MAX_REPLICATED_BYTES)
    }

    fn certify_with_limit(&mut self, limit: usize) -> Result<()> {
        self.db.ensure_serving()?;
        self.core.certify().map_err(commit_error)?;
        if !self.read_only {
            let mut mutations = Vec::new();
            self.core
                .visit_sealed(&self.db.resource, |item| {
                    if let (
                        Key::Row(table, key) | Key::CatalogRow(_, table, key),
                        Some(Intent::Row { value, generation }),
                    ) = (item.key, item.intent)
                    {
                        mutations.push(MutationRef {
                            table: *table,
                            key,
                            value: value.as_deref(),
                            generation: *generation,
                            was_present: item.local.value.is_some(),
                        });
                    }
                })
                .map_err(core)?;
            mutations.sort_unstable_by(|a, b| (a.table, a.key).cmp(&(b.table, b.key)));
            let bytes = encode_transaction(
                self.db.group,
                self.request,
                mutations.iter().copied(),
                None,
                limit,
            )?;
            self.command_hash = Some(crate::command::digest(&bytes));
            self.bytes = Some(bytes);
        }
        self.certified = true;
        Ok(())
    }
    pub fn bytes(&self) -> Result<&[u8]> {
        self.bytes
            .as_deref()
            .ok_or(Error::InvalidState("command unavailable"))
    }
    pub fn take_bytes(&mut self) -> Result<Vec<u8>> {
        self.bytes
            .take()
            .ok_or(Error::InvalidState("command unavailable"))
    }
    pub fn mark_submitted(&mut self) -> Result<()> {
        self.core.mark_submitted().map_err(core)?;
        self.submitted = true;
        Ok(())
    }
    pub fn mark_unknown(&mut self) -> Result<()> {
        self.core.mark_unknown().map_err(core)
    }
    pub fn mark_committed(&mut self) -> Result<()> {
        self.core.mark_committed().map_err(core)
    }
    pub fn mark_apply_failed(&mut self) -> Result<()> {
        self.db.fence();
        self.core.mark_apply_failed().map_err(core)
    }
    pub fn reject(&mut self) -> Result<()> {
        self.core.reject().map_err(core)?;
        self.submitted = false;
        Ok(())
    }
    pub fn complete_read_only(&mut self) -> Result<Position> {
        if !self.read_only || !self.certified {
            return Err(Error::InvalidState("not certified read-only"));
        }
        self.core.complete_read_only().map_err(core)?;
        Ok(self.position)
    }
    /// Finish a certified distributed write after the caller atomically applied
    /// the authoritative decision. This checks installation, never recertifies.
    pub fn complete_distributed(&mut self, commit_time: CommitTime) -> Result<()> {
        self.db.ensure_distributed()?;
        if !self.certified || self.read_only {
            return Err(Error::InvalidState("not a certified distributed write"));
        }
        let result = (|| {
            let _gate = crate::mutex(&self.db.apply_gate);
            let rocks = self.db.rocks();
            let mut failure = None;
            self.core
                .visit_sealed(&self.db.resource, |item| {
                    if let (
                        Key::Row(table, key) | Key::CatalogRow(_, table, key),
                        Some(Intent::Row { value, generation }),
                    ) = (item.key, item.intent)
                    {
                        let check = (|| {
                            if rocks.get(&data_key(*table, key))? != *value
                                || crate::distributed::decode_time(
                                    rocks.get(&crate::distributed::time_key(*table, key))?,
                                )? != commit_time
                                || optional_u64(
                                    rocks.get(&version_key(*table, key))?,
                                    "installed generation",
                                )? != *generation
                            {
                                return Err(Error::Corruption(
                                    "distributed installation mismatch".into(),
                                ));
                            }
                            Ok(())
                        })();
                        if let Err(error) = check {
                            failure = Some(error);
                        }
                    }
                })
                .map_err(core)?;
            if let Some(error) = failure {
                return Err(error);
            }
            self.core.mark_submitted().map_err(core)?;
            self.submitted = true;
            self.core.mark_committed().map_err(core)?;
            self.core.complete_applied().map_err(core)?;
            self.submitted = false;
            Ok(())
        })();
        if result.is_err() {
            self.db.fence();
        }
        result
    }
    pub fn complete_applied(&mut self) -> Result<Position> {
        let hash = self
            .command_hash
            .ok_or(Error::InvalidState("missing decided command"))?;
        let outcome = self
            .db
            .matching_outcome(self.request, hash)?
            .ok_or(Error::InvalidState("request not applied"))?;
        self.core.complete_applied().map_err(core)?;
        self.submitted = false;
        Ok(outcome.position)
    }
}
impl Drop for Prepared<'_> {
    fn drop(&mut self) {
        if self.submitted {
            self.db.fence();
        }
    }
}

fn commit_error(error: sto_core::LocalCommitError) -> Error {
    match error {
        sto_core::LocalCommitError::Aborted(sto_core::AbortReason::Conflict(_)) => Error::Conflict,
        sto_core::LocalCommitError::Aborted(sto_core::AbortReason::Capacity(
            CapacityError::VersionExhausted,
        )) => Error::VersionExhausted,
        _ => core(error),
    }
}

#[cfg(test)]
#[path = "range_dependency_tests.rs"]
mod range_dependency_tests;
