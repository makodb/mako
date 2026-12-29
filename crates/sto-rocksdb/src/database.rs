use crate::command::{digest, put_u64, Decoder};
use crate::layout::{Snapshot, Store as RocksBlobs};
use crate::replication::{Part, Segment, STAGING};
use crate::transaction::{Adapter, Key, KeyMeta, RangeState};
use crate::{
    core, mutex, ApplyOutcome, Command, CommandBody, Error, Outcome, OutcomeKind, Position,
    RequestId, Result, Worker,
};
use crate::{distributed::CLOCK, history::stamp, history_core, row::Version, MakoTimestamp};
use mako_rocksdb_store::{BlobOp, Blobs, BlockLayout, Durability};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, RwLock, Weak,
};
use sto_core::{
    LockClass, LockNamespaceId, RegisteredResource, ResourceClass, Runtime, RuntimeConfig,
};

pub(crate) const FORMAT: &[u8] = &[0, 0];
pub(crate) const APPLIED: &[u8] = &[0, 1];
pub(crate) const GENERATION: &[u8] = &[0, 4];
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    pub id: u64,
    pub name: String,
}
pub(crate) struct Generation {
    pub name: String,
    pub rocks: Arc<RocksBlobs>,
}

// The serialized native submitter can still be waking up on a former
// leader while another term folds outcomes or installs a checkpoint.
pub(crate) struct Receipt {
    pub request: RequestId,
    pub bytes: std::sync::OnceLock<Vec<u8>>,
}
/// Deterministic typed failure at the whole-batch native I/O boundary.
#[cfg(feature = "test-hooks")]
#[derive(Clone, Copy)]
pub enum ApplyFault {
    BeforeBatch = 1,
    AfterBatch = 2,
}
pub struct Database {
    pub(crate) root: PathBuf,
    pub(crate) public: PathBuf,
    pub(crate) group: u64,
    pub(crate) sync_writes: bool,
    pub(crate) block_layout: BlockLayout,
    pub(crate) distributed: bool,
    pub(crate) placement: crate::Placement,
    pub(crate) generation: RwLock<Generation>,
    pub(crate) retired: Mutex<Vec<Generation>>,
    pub(crate) apply_gate: Mutex<()>,
    pub(crate) opened_at: AtomicU64,
    pub(crate) epoch: Arc<AtomicU64>,
    pub(crate) read_epoch: Arc<AtomicU64>,
    pub(crate) pins: crate::history::Pins,
    pub(crate) pending_receipt: Mutex<Weak<Receipt>>,
    pub(crate) fenced: AtomicBool,
    pub(crate) runtime: Arc<Runtime>,
    pub(crate) resource: RegisteredResource<Adapter>,
    pub(crate) metadata: Mutex<BTreeMap<Key, Weak<KeyMeta>>>,
    pub(crate) next_lock: AtomicU64,
    pub(crate) range: Arc<RangeState>,
    #[cfg(feature = "test-hooks")]
    pub(crate) apply_fault: std::sync::atomic::AtomicU8,
    // The logical DB root, not a replaceable native generation, owns the lease.
    _root_lock: std::fs::File,
}
impl Database {
    pub fn property_int_value(&self, name: &str) -> Result<Option<u64>> {
        self.ensure_serving()?;
        self.rocks()
            .native
            .property_int_value(name)
            .map_err(Into::into)
    }
    /// Open a WAL-enabled database with a persistent durability identity.
    /// `false` skips foreground write synchronization and can lose acknowledged
    /// writes on power/machine crash; reopening or installing the opposite mode
    /// is rejected rather than upgrading weak history to durable history.
    pub fn open(path: impl AsRef<Path>, group: u64, sync_writes: bool) -> Result<Arc<Self>> {
        Self::open_with_layout(path, group, sync_writes, BlockLayout::Default)
    }

    /// Select packing for newly written SST blocks. This changes neither the
    /// logical storage format nor the durability contract of existing data.
    pub fn open_with_layout(
        path: impl AsRef<Path>,
        group: u64,
        sync_writes: bool,
        block_layout: BlockLayout,
    ) -> Result<Arc<Self>> {
        Self::open_mode(
            crate::directory::lock(path.as_ref(), true)?,
            group,
            sync_writes,
            false,
            None,
            block_layout,
            crate::Placement::Local,
        )
    }
    /// Separate format profile for externally decided distributed STO effects.
    pub fn open_distributed(
        path: impl AsRef<Path>,
        group: u64,
        sync_writes: bool,
    ) -> Result<Arc<Self>> {
        Self::open_mode(
            crate::directory::lock(path.as_ref(), true)?,
            group,
            sync_writes,
            true,
            None,
            BlockLayout::Default,
            crate::Placement::Local,
        )
    }
    /// Open managed data or adopt a stopped, timestamped generation-one seed
    /// with stable table identities. Plain RocksDB directories are refused.
    pub fn open_distributed_with_tables(
        path: impl AsRef<Path>,
        group: u64,
        sync_writes: bool,
        tables: &[Table],
    ) -> Result<Arc<Self>> {
        Self::open_with_placement(path, group, sync_writes, tables, crate::Placement::Local)
    }

    pub fn open_with_placement(
        path: impl AsRef<Path>,
        group: u64,
        sync_writes: bool,
        tables: &[Table],
        placement: crate::Placement,
    ) -> Result<Arc<Self>> {
        if !sync_writes && !matches!(placement, crate::Placement::Local) {
            return Err(Error::InvalidState(
                "S3 simulation requires synchronous persistence",
            ));
        }
        Self::open_locked(
            crate::directory::lock(path.as_ref(), true)?,
            group,
            sync_writes,
            Some(tables),
            placement,
        )
    }

    pub(crate) fn open_locked(
        directory: crate::directory::Directory,
        group: u64,
        sync_writes: bool,
        tables: Option<&[Table]>,
        placement: crate::Placement,
    ) -> Result<Arc<Self>> {
        let mut tables = tables.map(<[Table]>::to_vec);
        if let Some(tables) = &mut tables {
            tables.sort_by_key(|t| t.id);
        }
        let db = Self::open_mode(
            directory,
            group,
            sync_writes,
            true,
            tables.as_deref(),
            BlockLayout::Default,
            placement,
        )?;
        for table in tables.as_deref().unwrap_or_default() {
            if db.lookup_table(&table.name)?.as_ref() != Some(table) {
                return Err(Error::Corruption("column-family schema mismatch".into()));
            }
        }
        Ok(db)
    }

    pub(crate) fn open_mode(
        directory: crate::directory::Directory,
        group: u64,
        sync_writes: bool,
        distributed: bool,
        tables: Option<&[Table]>,
        block_layout: BlockLayout,
        placement: crate::Placement,
    ) -> Result<Arc<Self>> {
        let crate::directory::Opened {
            root,
            public,
            name,
            rocks,
            lock: root_lock,
        } = crate::directory::open(
            directory,
            group,
            sync_writes,
            distributed,
            tables,
            block_layout,
            &placement,
        )?;
        let expected = format_bytes(group, sync_writes);
        let opposite = format_bytes(group, !sync_writes);
        let format = rocks.get(FORMAT)?.ok_or_else(|| {
            Error::Corruption("selected generation has no format metadata".into())
        })?;
        if rocks.get(crate::distributed::PROFILE)?.as_deref()
            != distributed.then_some(crate::distributed::PROFILE_VALUE)
        {
            return Err(Error::Corruption(
                "storage application profile mismatch".into(),
            ));
        }
        if format == opposite {
            return Err(Error::Corruption(
                "database durability mode mismatch".into(),
            ));
        }
        if format != expected {
            return Err(Error::WrongGroup);
        }
        crate::recovery::database_id(&rocks)?;
        let position = read_position(&rocks)?;
        crate::recovery::receipt_base(&rocks, position, distributed)?;
        if (position.index == 0) != (position.term == 0) {
            return Err(Error::Corruption("invalid initial applied position".into()));
        }
        if position.index != 0 {
            let record = rocks
                .get(&entry_key(position.index))?
                .ok_or_else(|| Error::Corruption("missing applied-prefix receipt".into()))?;
            if record.len() != 40 || record[..8] != position.term.to_be_bytes() {
                return Err(Error::Corruption("applied-prefix receipt mismatch".into()));
            }
        }
        if !distributed {
            crate::history::validate_native(&rocks, position)?;
        }
        rocks.activate_history(rocks.history_mark())?;
        let data_generation = required_u64(rocks.get(GENERATION)?, "data generation")?;
        // Only a validated writer holding the controller lease can sweep a
        // previous process's discarded generation. Inspection is read-only.
        crate::checkpoint::finish_reclamation(&root)?;
        let runtime = Runtime::new(
            RuntimeConfig::new()
                .with_max_items_per_transaction(crate::MAX_OPERATIONS + 1)
                .with_max_locks_per_transaction(crate::MAX_OPERATIONS + 1),
        )
        .map_err(core)?;
        let object = runtime.register_object().map_err(core)?;
        let range = Arc::new(RangeState::new(data_generation));
        let epoch = Arc::new(AtomicU64::new(1));
        // Native sequence reads serialize at begin. A history advance
        // invalidates writers' generation checks but not those views.
        // Distributed reads retain their existing validation epoch.
        let read_epoch = if distributed {
            Arc::clone(&epoch)
        } else {
            Arc::new(AtomicU64::new(1))
        };
        let (writers, scanner) = Adapter::range_locks(&range);
        let resource = object
            .register_resource(
                ResourceClass::new(501).unwrap(),
                Adapter {
                    namespace: LockNamespaceId::new(object.object_id().get()).unwrap(),
                    runtime_id: object.runtime_id(),
                    lock_class: LockClass::new(501).unwrap(),
                    range: Arc::clone(&range),
                    epoch: Arc::clone(&epoch),
                    read_epoch: Arc::clone(&read_epoch),
                    writers,
                    scanner,
                },
            )
            .map_err(core)?;
        Ok(Arc::new(Self {
            root,
            public,
            group,
            sync_writes,
            block_layout,
            distributed,
            placement,
            generation: RwLock::new(Generation { name, rocks }),
            retired: Mutex::new(Vec::new()),
            apply_gate: Mutex::new(()),
            opened_at: AtomicU64::new(position.index),
            epoch,
            read_epoch,
            pins: Default::default(),
            pending_receipt: Mutex::default(),
            fenced: AtomicBool::new(false),
            runtime,
            resource,
            metadata: Mutex::new(BTreeMap::new()),
            next_lock: AtomicU64::new(3),
            range,
            #[cfg(feature = "test-hooks")]
            apply_fault: std::sync::atomic::AtomicU8::new(0),
            _root_lock: root_lock,
        }))
    }
    pub fn group(&self) -> u64 {
        self.group
    }

    /// Flush committed state while serialized with application. For a
    /// filesystem snapshot, pin the flushed generation's files until release.
    /// The caller must exclude writes and generation changes during the backup.
    pub fn flush(&self, retain_files: bool) -> Result<Option<crate::FileRetention>> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        let rocks = self.rocks();
        rocks.native.flush()?;
        Ok(retain_files
            .then(|| rocks.native.retain_files())
            .transpose()?)
    }
    pub fn attach_worker(self: &Arc<Self>) -> Result<Worker> {
        self.ensure_serving()?;
        Ok(Worker {
            db: Arc::clone(self),
            core: self.runtime.attach().map_err(core)?,
        })
    }
    #[cfg(feature = "test-hooks")]
    pub fn inject_apply_fault(&self, fault: ApplyFault) {
        self.apply_fault.store(fault as u8, Ordering::Release);
    }
    pub fn is_fenced(&self) -> bool {
        self.fenced.load(Ordering::Acquire)
    }
    pub fn fence(&self) {
        self.fenced.store(true, Ordering::Release);
    }
    pub(crate) fn ensure_serving(&self) -> Result<()> {
        if self.is_fenced() {
            Err(Error::Fenced)
        } else {
            Ok(())
        }
    }
    pub(crate) fn rocks(&self) -> Arc<RocksBlobs> {
        Arc::clone(
            &self
                .generation
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .rocks,
        )
    }
    pub(crate) fn snapshot(&self) -> Result<(Arc<Snapshot>, Position, u64)> {
        self.snapshot_for(false)
    }
    pub(crate) fn snapshot_for(&self, read_only: bool) -> Result<(Arc<Snapshot>, Position, u64)> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        let snapshot = Arc::new(self.rocks().snapshot()?);
        let position = decode_position(
            &snapshot
                .get(APPLIED)?
                .ok_or_else(|| Error::Corruption("missing applied position".into()))?,
        )?;
        let epoch = if read_only {
            &self.read_epoch
        } else {
            &self.epoch
        };
        Ok((snapshot, position, epoch.load(Ordering::Acquire)))
    }
    pub(crate) fn key_meta(&self, key: &Key) -> Result<Arc<KeyMeta>> {
        let _gate = mutex(&self.apply_gate);
        let mut metadata = mutex(&self.metadata);
        if let Some(meta) = metadata.get(key).and_then(Weak::upgrade) {
            return Ok(meta);
        }
        let Key::Row(table, bytes) = key else {
            return Err(Error::InvalidState("range key metadata"));
        };
        let generation = self
            .rocks()
            .inspect(*table, bytes, MakoTimestamp::MAX, |v| v.generation)?;
        let lock_id = self
            .next_lock
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |id| id.checked_add(1))
            .map_err(|_| Error::VersionExhausted)?;
        let meta = Arc::new(KeyMeta::new(generation, lock_id));
        // Dead weak handles are not a permanent key directory or value cache.
        if metadata.len() > 4096 && metadata.len().is_power_of_two() {
            metadata.retain(|_, value| value.strong_count() != 0);
        }
        metadata.insert(key.clone(), Arc::downgrade(&meta));
        Ok(meta)
    }
    pub fn applied(&self) -> Result<Position> {
        read_position(&self.rocks())
    }
    /// Exact retained replay identities, including no-ops. Conversion uses this
    /// under the exclusive database lease, never inferring terms from the head.
    pub fn entry_history(&self) -> Result<Vec<crate::distributed::Prefix>> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        let rocks = self.rocks();
        let head = read_position(&rocks)?;
        let mut history = Vec::new();
        let mut term = 0;
        let base = crate::recovery::receipt_base(&rocks, head, self.distributed)?;
        for index in base.max(1)..=head.index {
            let bytes = rocks
                .get(&entry_key(index))?
                .ok_or_else(|| Error::Corruption("missing replay identity".into()))?;
            if bytes.len() != 40 {
                return Err(Error::Corruption("invalid replay identity length".into()));
            }
            let next = u64::from_be_bytes(bytes[..8].try_into().unwrap());
            if next == 0 || next < term || next > head.term {
                return Err(Error::Corruption("invalid replay identity term".into()));
            }
            term = next;
            history.push(crate::distributed::Prefix {
                position: Position { index, term },
                fingerprint: bytes[8..].try_into().unwrap(),
            });
        }
        if term != head.term {
            return Err(Error::Corruption("replay identity head mismatch".into()));
        }
        Ok(history)
    }
    pub fn lookup_table(&self, name: &str) -> Result<Option<Table>> {
        self.ensure_serving()?;
        self.rocks()
            .get(&catalog_key(name))?
            .map(|id| {
                Ok(Table {
                    id: decode_u64(&id, "table id")?,
                    name: name.to_owned(),
                })
            })
            .transpose()
    }
    pub fn list_tables(&self) -> Result<Vec<Table>> {
        self.ensure_serving()?;
        let snapshot = self.rocks().snapshot()?;
        let mut tables = Vec::new();
        let mut failure = None;
        snapshot.scan(
            &[0, 2],
            Some(&[0, 3]),
            false,
            usize::MAX,
            &mut |key, value| {
                match String::from_utf8(key[2..].to_vec())
                    .map_err(|_| Error::Corruption("catalog UTF-8".into()))
                    .and_then(|name| {
                        Ok(Table {
                            id: decode_u64(value, "table id")?,
                            name,
                        })
                    }) {
                    Ok(table) => tables.push(table),
                    Err(error) => {
                        failure = Some(error);
                        return Ok(false);
                    }
                }
                Ok(true)
            },
        )?;
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(tables)
    }
    pub fn count(&self, table: u64) -> Result<u64> {
        self.ensure_serving()?;
        let rocks = self.rocks();
        if rocks.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        required_u64(rocks.get(&count_key(table))?, "table count")
    }
    pub fn outcome(&self, request: RequestId) -> Result<Option<Outcome>> {
        self.rocks()
            .get(&outcome_key(request))?
            .map(|bytes| decode_outcome(request, &bytes).map(|(_, outcome)| outcome))
            .transpose()
    }
    /// Called under apply_gate, before a local receipt can disappear. Keep
    /// its exact bytes for the original waiter only. The durable contents
    /// of all replicas remain independent of the presence of that waiter.
    pub(crate) fn retain_pending_receipt(&self) -> Result<()> {
        if let Some(held) = mutex(&self.pending_receipt).upgrade() {
            if held.bytes.get().is_none() {
                if let Some(bytes) = self.rocks().get(&outcome_key(held.request))? {
                    let _ = held.bytes.set(bytes);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn matching_outcome(
        &self,
        request: RequestId,
        expected: [u8; 32],
        held: Option<&Receipt>,
    ) -> Result<Option<Outcome>> {
        self.rocks()
            .get(&outcome_key(request))?
            .as_deref()
            .or_else(|| {
                held.filter(|r| r.request == request)?
                    .bytes
                    .get()
                    .map(Vec::as_slice)
            })
            .map(|bytes| {
                let (actual, outcome) = decode_outcome(request, bytes)?;
                if actual != expected {
                    return Err(Error::RequestReuse);
                }
                Ok(outcome)
            })
            .transpose()
    }
    fn ensure_local_apply(&self) -> Result<()> {
        if self.distributed {
            return Err(Error::InvalidState(
                "distributed profile requires external apply",
            ));
        }
        Ok(())
    }
    pub fn apply(&self, position: Position, bytes: &[u8]) -> Result<ApplyOutcome> {
        self.ensure_local_apply()?;
        self.apply_command(position, bytes, crate::MAX_COMMAND_BYTES, None)
    }
    fn apply_command(
        &self,
        position: Position,
        bytes: &[u8],
        limit: usize,
        receipt: Option<[u8; 32]>,
    ) -> Result<ApplyOutcome> {
        let command = match Command::decode_with_limit(bytes, limit) {
            Ok(command) => command,
            Err(error) => {
                self.fence();
                return Err(error);
            }
        };
        if command.group != self.group {
            self.fence();
            return Err(Error::WrongGroup);
        }
        self.apply_record(position, Some((&command, bytes)), None, receipt)
    }

    /// Apply one entry returned by `replication_frames`. A nonterminal entry
    /// advances the durable prefix without publishing a request outcome.
    pub fn apply_replication_frame(
        &self,
        position: Position,
        bytes: &[u8],
    ) -> Result<ApplyOutcome> {
        self.apply_frame(position, Some(bytes), None)
    }

    /// The host authenticates its ordered entry, including the host tag.
    /// The certified request hash still covers the original STO command.
    pub fn apply_ordered_frame(
        &self,
        position: Position,
        bytes: Option<&[u8]>,
        receipt: [u8; 32],
    ) -> Result<ApplyOutcome> {
        self.apply_frame(position, bytes, Some(receipt))
    }

    fn apply_frame(
        &self,
        position: Position,
        bytes: Option<&[u8]>,
        receipt: Option<[u8; 32]>,
    ) -> Result<ApplyOutcome> {
        self.ensure_local_apply()?;
        let Some(bytes) = bytes else {
            return self.apply_record(position, None, None, receipt);
        };
        match Segment::parse(self.group, bytes) {
            Ok(None) => self.apply_command(position, bytes, crate::MAX_REPLICATED_BYTES, receipt),
            Ok(Some(frame)) => self.apply_record(position, None, Some(frame), receipt),
            Err(error) => {
                self.fence();
                Err(error)
            }
        }
    }
    pub fn advance_applied(&self, position: Position) -> Result<ApplyOutcome> {
        self.apply_frame(position, None, None)
    }
    fn apply_record(
        &self,
        position: Position,
        command: Option<(&Command, &[u8])>,
        frame: Option<Segment<'_>>,
        receipt: Option<[u8; 32]>,
    ) -> Result<ApplyOutcome> {
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        let result = self.apply_locked(position, command, frame, receipt);
        if result.is_err() {
            self.fence();
        }
        result
    }
    fn apply_locked(
        &self,
        position: Position,
        command: Option<(&Command, &[u8])>,
        frame: Option<Segment<'_>>,
        receipt: Option<[u8; 32]>,
    ) -> Result<ApplyOutcome> {
        if position.index == 0 || position.term == 0 {
            return Err(Error::InvalidCommand("zero Raft position"));
        }
        let rocks = self.rocks();
        let previous = read_position(&rocks)?;
        // Replay checks bind the exact log entry. The STO decision must
        // instead match the hash of the original certified command.
        let physical = digest(
            frame
                .as_ref()
                .map_or_else(|| command.map_or(&[][..], |(_, bytes)| bytes), |f| f.bytes),
        );
        let hash = frame.as_ref().map_or(physical, |f| f.hash);
        let mut entry = position.term.to_be_bytes().to_vec();
        entry.extend_from_slice(&receipt.unwrap_or(physical));
        if position.index <= previous.index {
            if rocks.get(&entry_key(position.index))?.as_deref() != Some(entry.as_slice()) {
                return Err(Error::Corruption("conflicting replay position".into()));
            }
            let outcome = command
                .map(|(command, _)| command.request)
                .or_else(|| frame.as_ref().and_then(Segment::outcome))
                .map(|request| self.outcome(request))
                .transpose()?
                .flatten();
            return Ok(ApplyOutcome {
                outcome,
                duplicate: true,
                applied: previous,
            });
        }
        let expected = previous
            .index
            .checked_add(1)
            .ok_or(Error::VersionExhausted)?;
        if position.index != expected {
            return Err(Error::AppliedGap {
                expected,
                received: position.index,
            });
        }
        if position.term < previous.term {
            return Err(Error::Corruption("regressing applied term".into()));
        }
        let mut batch = Vec::<(Vec<u8>, Option<Cow<'_, [u8]>>)>::new();
        let decoded;
        let command = if let Some(frame) = frame {
            let pending = if frame.offset == 0 {
                None
            } else {
                rocks.get(STAGING)?
            };
            match frame.append(position, previous, pending)? {
                Part::Prefix(prefix) => {
                    batch.push((STAGING.to_vec(), Some(prefix.into())));
                    None
                }
                Part::Complete(full) => {
                    batch.push((STAGING.to_vec(), None));
                    decoded = full;
                    Some(&decoded)
                }
            }
        } else {
            if previous.term != position.term && previous.index > 0 {
                batch.push((STAGING.to_vec(), None));
            }
            command.map(|(command, _)| command)
        };
        let mut writes = Vec::new();
        let mut duplicate = false;
        let mut published = Vec::<(Key, u64)>::new();
        let mut data_generation = None;
        let outcome = if let Some(command) = command {
            if let Some(existing) = rocks.get(&outcome_key(command.request))? {
                let (old_hash, outcome) = decode_outcome(command.request, &existing)?;
                if hash != old_hash {
                    return Err(Error::RequestReuse);
                }
                duplicate = true;
                Some(outcome)
            } else {
                let kind = match &command.body {
                    CommandBody::CreateTable { name } => {
                        let id = if let Some(existing) = rocks.get(&catalog_key(name))? {
                            decode_u64(&existing, "table id")?
                        } else {
                            let id = position.index;
                            if rocks.get(&table_key(id))?.is_some() {
                                return Err(Error::Corruption("table ID collision".into()));
                            }
                            batch.push((catalog_key(name), Some(id.to_be_bytes().to_vec().into())));
                            batch.push((table_key(id), Some(Cow::Borrowed(name.as_bytes()))));
                            batch.push((count_key(id), Some(0u64.to_be_bytes().to_vec().into())));
                            id
                        };
                        OutcomeKind::Table(id)
                    }
                    CommandBody::Transaction {
                        commit_time,
                        mutations,
                        count_deltas,
                    } => {
                        if !crate::history::above_cutoff(rocks.cutoff(), commit_time.timestamp()) {
                            return Err(Error::StaleCommitTime);
                        }
                        for mutation in mutations {
                            let (old, previous, present) = rocks.inspect(
                                mutation.table,
                                &mutation.key,
                                MakoTimestamp::MAX,
                                |row| (row.generation, row.time, row.value.is_some()),
                            )?;
                            if history_core::next_generation(old) != Some(mutation.generation) {
                                return Err(Error::Corruption(
                                    "decided key generation does not extend prefix".into(),
                                ));
                            }
                            if present != mutation.was_present {
                                return Err(Error::Corruption(
                                    "decided row presence disagrees with prefix".into(),
                                ));
                            }
                            // Request and position duplicates returned above. This
                            // invariant check only detects malformed decided redo.
                            if history_core::at_or_before(
                                stamp(commit_time.timestamp()),
                                stamp(previous.timestamp()),
                            ) {
                                return Err(Error::StaleCommitTime);
                            }
                            writes.push(
                                Version {
                                    time: *commit_time,
                                    generation: mutation.generation,
                                    value: mutation.value.as_deref(),
                                }
                                .encode(mutation.table, &mutation.key)?,
                            );
                            published.push((
                                Key::Row(mutation.table, mutation.key.clone()),
                                mutation.generation,
                            ));
                        }
                        for (table, delta) in count_deltas {
                            let old = required_u64(rocks.get(&count_key(*table))?, "table count")?;
                            let count = old
                                .checked_add_signed(*delta)
                                .ok_or_else(|| Error::Corruption("table count overflow".into()))?;
                            batch.push((
                                count_key(*table),
                                Some(count.to_be_bytes().to_vec().into()),
                            ));
                        }
                        let generation = required_u64(rocks.get(GENERATION)?, "data generation")?
                            .checked_add(1)
                            .ok_or(Error::VersionExhausted)?;
                        batch.push((
                            GENERATION.to_vec(),
                            Some(generation.to_be_bytes().to_vec().into()),
                        ));
                        let floor = self.row_clock()?.max(commit_time.timestamp());
                        batch.push((CLOCK.to_vec(), Some(floor.to_be_bytes().to_vec().into())));
                        data_generation = Some(generation);
                        OutcomeKind::Transaction
                    }
                };
                let outcome = Outcome {
                    request: command.request,
                    position,
                    kind,
                };
                batch.push((
                    outcome_key(command.request),
                    Some(encode_outcome(&outcome, hash).into()),
                ));
                Some(outcome)
            }
        } else {
            None
        };
        if let Some(proof) = self.continuation(&rocks, previous)? {
            batch.push((crate::recovery::CONTINUATION.to_vec(), Some(proof.into())));
        }
        batch.push((entry_key(position.index), Some(entry.into())));
        batch.push((APPLIED.to_vec(), Some(position_bytes(position).into())));
        let ops: Vec<_> = batch
            .iter()
            .map(|(key, value)| match value {
                Some(value) => BlobOp::Put { key, val: value },
                None => BlobOp::Delete { key },
            })
            .collect();
        // This is the one fallible whole-transaction storage boundary. An error
        // can be ambiguous: apply_record fences and recovery inspects this batch.
        #[cfg(feature = "test-hooks")]
        let fault = self.apply_fault.swap(0, Ordering::AcqRel);
        #[cfg(feature = "test-hooks")]
        if fault == ApplyFault::BeforeBatch as u8 {
            return Err(Error::Storage("injected before atomic batch".into()));
        }
        rocks.write_rows(&writes, &ops)?;
        #[cfg(feature = "test-hooks")]
        if fault == ApplyFault::AfterBatch as u8 {
            return Err(Error::Storage("injected ambiguous atomic batch".into()));
        }
        let metadata = mutex(&self.metadata);
        for (key, generation) in published {
            if let Some(meta) = metadata.get(&key).and_then(Weak::upgrade) {
                meta.generation.store(generation, Ordering::Release);
            }
        }
        if let Some(generation) = data_generation {
            self.range.generation.store(generation, Ordering::Release);
        }
        Ok(ApplyOutcome {
            outcome,
            duplicate,
            applied: position,
        })
    }
}
pub(crate) fn table_key(table: u64) -> Vec<u8> {
    let mut bytes = vec![0, 3];
    put_u64(&mut bytes, table);
    bytes
}
pub(crate) fn count_key(table: u64) -> Vec<u8> {
    let mut bytes = vec![0, 5];
    put_u64(&mut bytes, table);
    bytes
}
pub(crate) fn catalog_key(name: &str) -> Vec<u8> {
    let mut bytes = vec![0, 2];
    bytes.extend_from_slice(name.as_bytes());
    bytes
}
pub(crate) fn outcome_key(request: RequestId) -> Vec<u8> {
    let mut bytes = vec![0, 7];
    put_u64(&mut bytes, request.client);
    put_u64(&mut bytes, request.sequence);
    bytes
}
pub(crate) fn entry_key(index: u64) -> Vec<u8> {
    let mut bytes = vec![0, 8];
    put_u64(&mut bytes, index);
    bytes
}
pub(crate) fn durability(sync_writes: bool) -> Durability {
    if sync_writes {
        Durability::Sync
    } else {
        Durability::Wal
    }
}
const SYNC_FORMAT: &[u8; 8] = b"STORDB04";
const ASYNC_FORMAT: &[u8; 8] = b"STORDBA4";

pub(crate) fn check_format_version(bytes: &[u8]) -> Result<()> {
    if !bytes.starts_with(SYNC_FORMAT) && !bytes.starts_with(ASYNC_FORMAT) {
        return Err(Error::Corruption("unsupported data format".into()));
    }
    Ok(())
}

pub(crate) fn format_bytes(group: u64, sync_writes: bool) -> Vec<u8> {
    // Async is a distinct, incompatible durability identity.
    let mut bytes = if sync_writes { SYNC_FORMAT } else { ASYNC_FORMAT }.to_vec();
    put_u64(&mut bytes, group);
    // The adoption intent, selected generation and immutable images must
    // agree on the timestamped layout, even before any rows are present.
    bytes.extend_from_slice(mako_rocksdb_store::versioned::COMPARATOR_NAME.as_bytes());
    bytes
}

pub(crate) fn position_bytes(position: Position) -> Vec<u8> {
    let mut bytes = position.index.to_be_bytes().to_vec();
    put_u64(&mut bytes, position.term);
    bytes
}
pub(crate) fn decode_position(bytes: &[u8]) -> Result<Position> {
    if bytes.len() != 16 {
        return Err(Error::Corruption("position length".into()));
    }
    Ok(Position {
        index: decode_u64(&bytes[..8], "position index")?,
        term: decode_u64(&bytes[8..], "position term")?,
    })
}
pub(crate) fn read_position(rocks: &RocksBlobs) -> Result<Position> {
    decode_position(
        &rocks
            .get(APPLIED)?
            .ok_or_else(|| Error::Corruption("missing applied position".into()))?,
    )
}
pub(crate) fn decode_u64(bytes: &[u8], what: &str) -> Result<u64> {
    Ok(u64::from_be_bytes(bytes.try_into().map_err(|_| {
        Error::Corruption(format!("invalid {what}"))
    })?))
}
pub(crate) fn required_u64(bytes: Option<Vec<u8>>, what: &str) -> Result<u64> {
    decode_u64(
        &bytes.ok_or_else(|| Error::Corruption(format!("missing {what}")))?,
        what,
    )
}
fn encode_outcome(outcome: &Outcome, hash: [u8; 32]) -> Vec<u8> {
    let mut bytes = hash.to_vec();
    bytes.extend_from_slice(&position_bytes(outcome.position));
    match outcome.kind {
        OutcomeKind::Transaction => bytes.push(0),
        OutcomeKind::Table(table) => {
            bytes.push(1);
            put_u64(&mut bytes, table);
        }
    }
    bytes
}
fn decode_outcome(request: RequestId, bytes: &[u8]) -> Result<([u8; 32], Outcome)> {
    let mut input = Decoder(bytes);
    let hash = input.take(32)?.try_into().unwrap();
    let position = Position {
        index: input.u64()?,
        term: input.u64()?,
    };
    let kind = match input.byte()? {
        0 => OutcomeKind::Transaction,
        1 => OutcomeKind::Table(input.u64()?),
        _ => return Err(Error::Corruption("outcome tag".into())),
    };
    if !input.0.is_empty() {
        return Err(Error::Corruption("outcome trailing bytes".into()));
    }
    Ok((
        hash,
        Outcome {
            request,
            position,
            kind,
        },
    ))
}
