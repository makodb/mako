use crate::command::{encode_transaction, MutationRef};
use crate::database::{required_u64, GENERATION};
use crate::layout::Snapshot;
use crate::{core, Database, Error, Position, RequestId, Result, MAX_COMMAND_BYTES, MAX_KEY_BYTES};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use sto_core::clock::distributed::{global_distributed, CommitTime};
use sto_core::clock::MakoTimestamp;
use sto_core::{
    AcquireContext, AcquireError, Active, CapacityError, CheckError, CleanupContext,
    CleanupDisposition, CleanupItem, CommitVersionRequirement, Conflict, ExecutionCheckContext,
    InstallContext, InstallItem, ItemInitError, LocalCommit, LockClass, LockContext,
    LockDisposition, LockIdentity, LockNamespaceId, LockRequest, LockUse, ObservationOrder,
    OpacityToken, PredicateContext, PreflightItem, PrepareError, ReleaseContext, RuntimeId,
    TObject, TransactionLock, ValidationContext, WorkerContext,
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Key {
    Range,
    Row(u64, Vec<u8>),
}
pub(crate) struct KeyMeta {
    pub generation: AtomicU64,
    held: AtomicBool,
    identity: u64,
}
impl KeyMeta {
    pub fn new(generation: u64, identity: u64) -> Self {
        Self {
            generation: AtomicU64::new(generation),
            held: AtomicBool::new(false),
            identity,
        }
    }
}
pub(crate) struct KeyGuard {
    before: u64,
}
impl TransactionLock for KeyMeta {
    type Guard = KeyGuard;
    fn try_acquire(
        &self,
        _: &LockIdentity,
        _: &AcquireContext<'_>,
    ) -> std::result::Result<KeyGuard, AcquireError> {
        self.held
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| AcquireError::from(Conflict::LockBusy))?;
        Ok(KeyGuard {
            before: self.generation.load(Ordering::Acquire),
        })
    }
    fn release(&self, _: &mut KeyGuard, _: LockDisposition, _: &ReleaseContext<'_>) {
        self.held.store(false, Ordering::Release);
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

    pub(crate) fn idle(&self) -> bool {
        self.reservations.load(Ordering::Acquire) == 0
    }

    fn reserve_writer(&self) -> std::result::Result<(), AcquireError> {
        // One reservation per owning STO worker and at most one raw replay
        // under the apply gate. The checked OwnerId domain bounds this count
        // far below EXCLUSIVE. Fetch-add avoids spurious point conflicts.
        let before = self.reservations.fetch_add(1, Ordering::AcqRel);
        if before & EXCLUSIVE != 0 {
            self.reservations.fetch_sub(1, Ordering::Release);
            return Err(Conflict::LockBusy.into());
        }
        if self
            .generation
            .load(Ordering::Acquire)
            .checked_add(before + 1)
            .is_none()
        {
            self.reservations.fetch_sub(1, Ordering::Release);
            return Err(CapacityError::VersionExhausted.into());
        }
        Ok(())
    }
}
/// Bootstrap and unpositioned replay are not decided log entries. They must
/// not write through another participant's lock. The apply gate prevents a
/// new KeyMeta from being created while this guard protects existing ones.
pub(crate) struct ReplayGuard<'a> {
    range: &'a RangeState,
    keys: Vec<Arc<KeyMeta>>,
}
impl<'a> ReplayGuard<'a> {
    pub fn acquire(range: &'a RangeState) -> Result<Self> {
        range.reserve_writer().map_err(|err| match err {
            AcquireError::Conflict(_) => Error::Conflict,
            AcquireError::Capacity(_) => Error::VersionExhausted,
            AcquireError::Fault(_) => core(err),
        })?;
        Ok(Self {
            range,
            keys: Vec::new(),
        })
    }
    pub fn lock(&mut self, meta: Arc<KeyMeta>, observed: u64) -> Result<()> {
        meta.held
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Conflict)?;
        let current = meta.generation.load(Ordering::Acquire);
        self.keys.push(meta);
        if current != observed {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
impl Drop for ReplayGuard<'_> {
    fn drop(&mut self) {
        for key in &self.keys {
            key.held.store(false, Ordering::Release);
        }
        self.range.reservations.fetch_sub(1, Ordering::Release);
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
            self.state.reserve_writer()?;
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
    pub read_epoch: Arc<AtomicU64>,
    pub writers: Arc<RangeLock>,
    pub scanner: Arc<RangeLock>,
}
impl Adapter {
    fn epoch(&self, snapshot_read: bool) -> u64 {
        let epoch = if snapshot_read {
            &self.read_epoch
        } else {
            &self.epoch
        };
        epoch.load(Ordering::Acquire)
    }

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
    time: CommitTime,
    version: u64,
    epoch: u64,
    scan: bool,
    snapshot_read: bool,
}
pub(crate) struct Observation {
    version: u64,
    epoch: u64,
    meta: Option<Arc<KeyMeta>>,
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
            time: CommitTime::ZERO,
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
        if item.local().epoch != self.epoch(item.local().snapshot_read) {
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
            Key::Row(_, _) if item.intent().is_some() => {
                let meta = item
                    .local()
                    .meta
                    .as_ref()
                    .expect("initialized row metadata");
                let lock = cx.try_lock(LockRequest::new(
                    self.identity(meta.identity),
                    Arc::clone(meta),
                ))?;
                let next = crate::history_core::next_generation(item.local().version)
                    .ok_or(CapacityError::VersionExhausted)?;
                if let Some(Intent::Row { generation, .. }) = item.intent_mut() {
                    *generation = next;
                }
                Ok(Held::Key(lock))
            }
            _ => Ok(Held::None),
        }
    }
    fn revalidate_read(
        &self,
        _: &Key,
        observed: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> std::result::Result<(), CheckError> {
        self.validate_unlocked(observed)
    }
    fn revalidate_predicate(
        &self,
        _: &Key,
        observed: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> std::result::Result<ObservationOrder, CheckError> {
        self.validate_unlocked(observed)?;
        Ok(ObservationOrder::Unordered)
    }
    fn check_predicate(
        &self,
        _: &Key,
        observed: &Observation,
        held: &Held,
        cx: &PredicateContext<'_>,
    ) -> std::result::Result<Observation, CheckError> {
        if let Held::Range(token) = held {
            cx.guard(token)?;
        }
        if observed.epoch != self.epoch(observed.snapshot_read)
            || (!observed.snapshot_read
                && self.range.generation.load(Ordering::Acquire) != observed.version)
        {
            return Err(Conflict::PredicateValidation.into());
        }
        Ok(Observation {
            version: observed.version,
            epoch: observed.epoch,
            meta: None,
            snapshot_read: observed.snapshot_read,
        })
    }
    fn check(
        &self,
        _: &Key,
        observed: &Observation,
        held: &Held,
        cx: &ValidationContext<'_>,
    ) -> std::result::Result<(), CheckError> {
        if observed.epoch != self.epoch(observed.snapshot_read) {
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
        let valid = observed.epoch == self.epoch(observed.snapshot_read)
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
        let (snapshot, position, epoch) = self.db.snapshot_for(snapshot_read)?;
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
        })
    }
}

/// A committed read view that can outlive its worker and be used by later
/// read-only transactions from the same database generation.
#[derive(Clone)]
pub struct ReadSnapshot {
    db: Arc<Database>,
    snapshot: Arc<Snapshot>,
    position: Position,
    epoch: u64,
    pin: Option<Arc<crate::history::Pin>>,
}

impl ReadSnapshot {
    /// Register the committed sequence for an application retaining a
    /// native read between requests. Nested readers share the same lease.
    pub fn pin_native(mut self) -> Result<Self> {
        if self.db.distributed {
            return Err(Error::InvalidState("expected a native database"));
        }
        if self.pin.is_none() {
            let time =
                crate::distributed::decode_clock(self.snapshot.get(crate::distributed::CLOCK)?)?;
            let pin = crate::history::Pin {
                time,
                read_at: None,
                epoch: self.epoch,
            };
            self.pin = Some(self.db.pins.register(pin, || Ok(()))?);
        }
        Ok(self)
    }

    /// Select the most recent retained version of an application marker
    /// matching the predicate. Subsequent streaming reads use that commit's
    /// HLC for *every* key, including metadata stored in the row family.
    pub fn select_version(
        &mut self,
        table: u64,
        marker: &[u8],
        limit: usize,
        mut select: impl FnMut(MakoTimestamp, &[u8]) -> Result<bool>,
    ) -> Result<bool> {
        if self.db.distributed || marker.len() > MAX_KEY_BYTES || limit == 0 || self.historical() {
            return Err(Error::InvalidState("invalid native snapshot selection"));
        }
        let mut upper = marker.to_vec();
        upper.push(0);
        let (native, name) = self.snapshot.native_family(table)?;
        let mut found = None;
        let mut remaining = limit;
        native.scan_versions::<Error>(name, marker, Some(&upper), |_, bytes, suffix| {
            let row = self
                .snapshot
                .decode_entry(bytes, MakoTimestamp::MAX, suffix)?;
            let time = row.time.timestamp();
            if time < self.snapshot.cutoff {
                return Ok(false);
            }
            if let Some(value) = row.value {
                if select(time, value)? {
                    found = Some(time);
                    return Ok(false);
                }
            }
            remaining -= 1;
            Ok(remaining != 0)
        })?;
        let Some(time) = found else {
            return Ok(false);
        };
        let pin = crate::history::Pin {
            time,
            read_at: Some(time),
            epoch: self.epoch,
        };
        self.pin = Some(self.db.pins.register(pin, || {
            let current = self.db.history_cutoff();
            crate::history::check_read(current, time)?;
            if current == time && self.snapshot.cutoff != current {
                // The anchor now needs the exact-cutoff read path. Reacquire
                // a snapshot whose boundary reflects that publication.
                return Err(Error::Conflict);
            }
            Ok(())
        })?);
        Ok(true)
    }

    pub fn historical(&self) -> bool {
        self.pin.as_ref().is_some_and(|pin| pin.read_at.is_some())
    }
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
        let (snapshot, position, epoch) = self.snapshot_for(true)?;
        let value = snapshot.read(table, marker, MakoTimestamp::MAX)?.value;
        let view = ReadSnapshot {
            db: Arc::clone(self),
            snapshot,
            position,
            epoch,
            pin: None,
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
}
impl<'worker> Transaction<'worker> {
    pub fn position(&self) -> Position {
        self.position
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
            pin: None,
        }))
    }

    /// Select the view for get_read_only and visit_read_only. Ordinary get/scan
    /// still observe this transaction's begin position, allowing callers to
    /// validate current metadata while consuming a retained data cursor.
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

    fn streaming_snapshot(&self) -> (Arc<Snapshot>, MakoTimestamp) {
        if let Some(view) = &self.read_snapshot {
            let at = view.pin.as_ref().and_then(|pin| pin.read_at);
            (Arc::clone(&view.snapshot), at.unwrap_or(MakoTimestamp::MAX))
        } else {
            (Arc::clone(&self.snapshot), MakoTimestamp::MAX)
        }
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
        let row = self.snapshot.read(table, key, MakoTimestamp::MAX)?;
        let value = row.value;
        let time = row.time;
        let version = row.generation;
        let meta = self.db.key_meta(&logical)?;
        self.core
            .with_item(&self.db.resource, logical.clone(), |item| {
                item.add_read(Observation {
                    version,
                    epoch: self.epoch,
                    meta: Some(Arc::clone(&meta)),
                    snapshot_read: self.snapshot_read,
                })?;
                *item.local_mut() = Local {
                    snapshot: Some(Arc::clone(&self.snapshot)),
                    meta: Some(meta),
                    value,
                    time,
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
                        time: CommitTime::ZERO,
                        version: generation,
                        epoch: self.epoch,
                        scan: false,
                        snapshot_read: self.snapshot_read,
                    };
                }
                if scan && !item.local().scan {
                    item.set_predicate(Observation {
                        version: generation,
                        epoch: self.epoch,
                        meta: None,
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
        let logical = self.ensure_row(table, key)?;
        self.core
            .with_item(&self.db.resource, logical, |item| Ok(item.local().time))
            .map_err(core)
    }
    /// Conservative predicate dependency includes tombstones and omitted rows.
    pub fn distributed_range_dependency(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
    ) -> Result<MakoTimestamp> {
        self.db.ensure_distributed()?;
        self.range(true, false)?;
        let mut dependency = MakoTimestamp::ZERO;
        let scan = self.snapshot.visit(
            table,
            start,
            end,
            false,
            MakoTimestamp::MAX,
            |_, version| {
                dependency = dependency.max(version.time.timestamp());
                Ok(true)
            },
        );
        if let Err(error) = scan {
            self.failed = true;
            return Err(error);
        }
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
        if self.exists(table, key)? {
            self.failed = true;
            return Err(Error::AlreadyExists);
        }
        self.put(table, key, value)
    }
    fn write(&mut self, table: u64, key: &[u8], value: Option<Vec<u8>>) -> Result<()> {
        if self.snapshot_read {
            self.failed = true;
            return Err(Error::InvalidState("snapshot transaction is read-only"));
        }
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
            let (snapshot, at) = self.streaming_snapshot();
            self.range(true, false)?;
            Ok(snapshot.read(table, key, at)?.value)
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
            if !crate::history::valid_bound(start)
                || end.is_some_and(|end| !crate::history::valid_bound(end))
            {
                return Err(Error::TooLarge);
            }
            let (snapshot, at) = self.streaming_snapshot();
            self.range(true, false)?;
            snapshot.visit(table, start, end, reverse, at, |key, row| {
                Ok(row.value.is_none_or(|value| visitor(key, value)))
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
        if !crate::history::valid_bound(start)
            || end.is_some_and(|end| !crate::history::valid_bound(end))
        {
            return Err(Error::TooLarge);
        }
        self.snapshot.name(table)?;
        self.range(true, false)?;
        if limit == 0 || end.is_some_and(|end| end <= start) {
            return Ok(Vec::new());
        }
        // This is a disposable merge index of core-owned intents, never another
        // transaction write set. Reads and mutations remain solely in STO.
        let mut staged = BTreeMap::new();
        self.core
            .visit_items(&self.db.resource, |item| {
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
        let mut rows = BTreeMap::new();
        let mut bytes = 0usize;
        self.snapshot.visit(
            table,
            start,
            end,
            reverse,
            MakoTimestamp::MAX,
            |key, row| {
                let Some(value) = row.value else {
                    return Ok(true);
                };
                if !staged.contains_key(key) {
                    bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                    if bytes > MAX_COMMAND_BYTES {
                        return Err(Error::TooLarge);
                    }
                    rows.insert(key.to_vec(), value.to_vec());
                }
                // At most limit unstaged rows are needed; staged values can only
                // displace these, while tombstones have already been filtered.
                Ok(rows.len() < limit)
            },
        )?;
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
            receipt: None,
            vote: None,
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
    receipt: Option<Arc<crate::database::Receipt>>,
    vote: Option<CommitTime>,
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
        if !self.read_only && !self.db.distributed {
            // Under the retained locks, before submission. The durable floor
            // survives restart and a backwards wall-clock step.
            let timestamp = global_distributed()
                .reserve_after(self.db.row_clock()?)
                .map_err(|_| Error::VersionExhausted)?;
            self.seal(CommitTime::new(timestamp, Default::default()), limit)?;
        }
        self.certified = true;
        Ok(())
    }

    /// Freeze the coordinator's final time before returning redo for a vote.
    /// A retry must use the identical descriptor. In particular the install
    /// after a durable decision must not try to admit the same write again.
    pub fn admit_distributed(&mut self, time: CommitTime) -> Result<()> {
        self.db.ensure_distributed()?;
        if !self.certified || !time.is_valid() {
            return Err(Error::InvalidState("uncertified or invalid vote"));
        }
        match self.vote {
            Some(prior) if prior == time => return Ok(()),
            Some(_) => return Err(Error::InvalidState("changed prepared time")),
            None => {}
        }
        if !self.read_only {
            self.seal(time, MAX_COMMAND_BYTES)?;
        }
        self.vote = Some(time);
        Ok(())
    }

    fn seal(&mut self, time: CommitTime, limit: usize) -> Result<()> {
        // A retired deletion no longer supplies its own dependency. This
        // check still runs under the original row locks before the first vote.
        if !crate::history::above_cutoff(self.db.history_cutoff(), time.timestamp()) {
            return Err(Error::StaleCommitTime);
        }
        let mut mutations = Vec::new();
        let mut failure = None;
        self.core
            .visit_sealed(&self.db.resource, |item| {
                if let (Key::Row(table, key), Some(Intent::Row { value, generation })) =
                    (item.key, item.intent)
                {
                    let meta = item.local.meta.as_ref().expect("locked row");
                    // STO already matched the guard to this observation. The
                    // generation and HLC were decoded from the very same row.
                    let locked = meta.held.load(Ordering::Acquire);
                    let current = meta.generation.load(Ordering::Acquire);
                    if item.local.epoch != self.db.epoch.load(Ordering::Acquire) {
                        failure = Some(Error::Conflict);
                        return;
                    }
                    if !crate::history_core::can_vote(
                        locked,
                        current,
                        item.local.version,
                        crate::history::stamp(item.local.time.timestamp()),
                        crate::history::stamp(time.timestamp()),
                    ) {
                        failure = Some(if !locked || current != item.local.version {
                            Error::Conflict
                        } else {
                            Error::StaleCommitTime
                        });
                        return;
                    }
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
        if let Some(error) = failure {
            return Err(error);
        }
        mutations.sort_unstable_by(|a, b| (a.table, a.key).cmp(&(b.table, b.key)));
        let bytes = encode_transaction(
            self.db.group,
            self.request,
            time,
            mutations.iter().copied(),
            None,
            limit,
        )?;
        self.command_hash = Some(crate::command::digest(&bytes));
        self.bytes = Some(bytes);
        Ok(())
    }

    /// Visit the locked writes without copying a row, for limits that belong
    /// to the caller. The visitor's first error is returned.
    pub fn visit_writes<E: From<Error>>(
        &mut self,
        mut visitor: impl FnMut(u64, &[u8], Option<&[u8]>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut result = Ok(());
        self.core
            .visit_sealed(&self.db.resource, |item| {
                if let (true, Key::Row(table, key), Some(Intent::Row { value, .. })) =
                    (result.is_ok(), item.key, item.intent)
                {
                    result = visitor(*table, key, value.as_deref());
                }
            })
            .map_err(core)?;
        result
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

    /// Native ordered history assumes a single submitting writer. Hold the
    /// confirmed installation evidence until that writer completes, even if
    /// a subsequent leader has already advanced history in the meantime.
    pub fn retain_native_receipt(&mut self) -> Result<()> {
        let mut pending = crate::mutex(&self.db.pending_receipt);
        if self.db.distributed
            || self.command_hash.is_none()
            || self.submitted
            || pending.strong_count() != 0
        {
            return Err(Error::InvalidState("expected one certified native writer"));
        }
        let held = Arc::new(crate::database::Receipt {
            request: self.request,
            bytes: Default::default(),
        });
        *pending = Arc::downgrade(&held);
        self.receipt = Some(held);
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
    /// A persistent completion already installed the rows, so this is an
    /// exact replay. With an in-memory decision this is the first installation.
    pub fn install_distributed(&mut self, time: CommitTime) -> Result<()> {
        if self.vote != Some(time) || self.read_only {
            return Err(Error::InvalidState("install without matching vote"));
        }
        let mut rows = Vec::new();
        self.core
            .visit_sealed(&self.db.resource, |item| {
                if let (Key::Row(table, key), Some(Intent::Row { value, .. })) =
                    (item.key, item.intent)
                {
                    rows.push(crate::distributed::Row {
                        table: *table,
                        key: key.clone(),
                        value: value.clone(),
                        commit_time: time,
                    });
                }
            })
            .map_err(core)?;
        self.db.apply_reserved(&rows)?;
        self.complete_distributed(time)
    }

    /// Finish a certified distributed write after the caller atomically applied
    /// the authoritative decision. This checks installation, never recertifies.
    pub fn complete_distributed(&mut self, commit_time: CommitTime) -> Result<()> {
        self.db.ensure_distributed()?;
        if !self.certified || self.read_only || self.vote != Some(commit_time) {
            return Err(Error::InvalidState("not a certified distributed write"));
        }
        let result = (|| {
            let _gate = crate::mutex(&self.db.apply_gate);
            let rocks = self.db.rocks();
            let mut failure = None;
            self.core
                .visit_sealed(&self.db.resource, |item| {
                    if let (Key::Row(table, key), Some(Intent::Row { value, generation })) =
                        (item.key, item.intent)
                    {
                        let check = (|| {
                            let row = rocks.read(*table, key, commit_time.timestamp())?;
                            if row.value != *value
                                || row.time != commit_time
                                || row.generation != *generation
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
            .matching_outcome(self.request, hash, self.receipt.as_deref())?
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
