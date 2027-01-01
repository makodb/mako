//! Shared local and Raft log application. The pluggable Masstree path derives
//! its protocol index and data from RocksDB plus the committed log.
//! A locally installed proposal is identified by owned bytes and is never
//! replayed into its own retained locks. An internal writer keeps ownership
//! through resolution, even when its successor delivers the terminal record.
use crate::{
    application::Index,
    migration::Schema,
    redo,
    storage::{engine, CommitLog, CommitPermit, Store},
    wire::{self, Error, ErrorCode, Result},
};
use parking_lot::{Mutex, RwLock};
use raft_host::{Host, JournalPlacement, OrderedEntry, Position, ProposalStatus, StateMachine};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, OnceLock,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use sto_core::clock::{distributed::CommitTime, MakoTimestamp};
use sto_core::protocol::journal::{self, Entry, Journal, Record, Transaction, TransactionId};
use sto_core::protocol::sessions::{self, Sessions, Stamp};
#[path = "log_session.rs"]
mod session;

#[cfg(feature = "rocksdb-engine")]
pub(crate) mod group;
#[path = "log_history.rs"]
pub(crate) mod history;
#[cfg(all(test, feature = "rocksdb-engine"))]
#[path = "log_internal_tests.rs"]
mod internal_tests;
mod materialization;
#[path = "log_seed.rs"]
mod seed;
#[cfg(all(test, feature = "rocksdb-engine"))]
#[path = "log_startup_tests.rs"]
pub(crate) mod startup;
#[path = "log_ownership.rs"]
pub(crate) mod ownership;
pub use materialization::Options as MaterializationOptions;
pub use raft_host::{DEFAULT_LOG_CACHE_BYTES, DEFAULT_LOG_CACHE_ENTRIES};

/// Set one process-wide byte and entry limit for direct journal entries.
pub fn set_log_cache_limits(bytes: usize, entries: usize) -> Result<()> {
    raft_host::set_log_cache_limits(bytes, entries).map_err(ownership::host_error)
}
#[cfg(feature = "adoption-test-hooks")]
pub use raft_host::after_snapshot_file;
#[path = "log_rebuild.rs"]
mod rebuild;
pub use rebuild::{
    rebuild, rebuild_with, rebuild_with_journal, recovery_identity,
    recovery_identity_with_placement, recovery_identity_with_placements, RecoveryIdentity,
};
const _: () = assert!(raft_host::MAX_COMMAND_BYTES >= crate::wire::MAX_BYTES);
const COMMAND_VERSION: u32 = 3;

#[derive(Serialize, Deserialize)]
struct JournalCommand {
    version: u32,
    incarnation: u64,
    sequence: u64,
    stamp: Stamp,
    operation: Operation,
}
#[derive(Serialize, Deserialize)]
enum Operation {
    Record(Box<Record>),
    Session(sessions::Command),
}
fn storage(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorCode::Fatal, error.to_string())
}
fn changed_leader() -> Error {
    storage("leadership changed with active prepared transactions; recovery required")
}

fn stored_table_id(id: u64) -> Result<u16> {
    u16::try_from(id).map_err(|_| ownership::corrupt(format!("invalid stored table ID {id}")))
}

fn stored_table(schema: &Schema, id: u16) -> Result<wire::TableKey> {
    schema
        .key_for_log(id)
        .map_err(|_| ownership::corrupt(format!("stored table ID {id} is absent from the schema")))
}

enum ReplayWork {
    Stop,
    ResetAccelerator(mpsc::SyncSender<Result<()>>),
    Tables(Vec<u16>, mpsc::SyncSender<Result<()>>),
    Apply(Vec<redo::Row>, mpsc::SyncSender<Result<()>>),
    Bootstrap(
        Arc<dyn mako_storage_api::PersistentApplication>,
        bool,
        mpsc::SyncSender<Result<()>>,
    ),
}
struct Replay {
    sender: mpsc::SyncSender<ReplayWork>,
    thread: Mutex<Option<JoinHandle<()>>>,
}
impl Replay {
    fn start(store: &Arc<Store>, schema: Arc<Schema>) -> Result<Self> {
        let weak = Arc::downgrade(store);
        let database = store.database.clone();
        let (send, recv) = mpsc::sync_channel::<ReplayWork>(16);
        let (ready, started) = mpsc::sync_channel(1);
        #[cfg(all(test, feature = "rocksdb-engine"))]
        let mut pause = startup::REPLAY_PAUSE.take();
        let thread = std::thread::Builder::new()
            .name("mako-replay".into())
            .spawn(move || {
                let mut worker = match database.worker() {
                    Ok(worker) => worker,
                    Err(error) => {
                        let _ = ready.send(Err(engine(error)));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                while let Ok(work) = recv.recv() {
                    let (rows, reply) = match work {
                        ReplayWork::Stop => break,
                        ReplayWork::ResetAccelerator(reply) => {
                            let result = weak
                                .upgrade()
                                .ok_or_else(|| storage("shard store stopped"))
                                .and_then(|store| store.reset_accelerator(&mut worker));
                            let _ = reply.send(result);
                            continue;
                        }
                        ReplayWork::Tables(ids, reply) => {
                            let result = (|| {
                                let store = weak
                                    .upgrade()
                                    .ok_or_else(|| storage("shard store stopped"))?;
                                #[cfg(all(test, feature = "rocksdb-engine"))]
                                startup::with_store(&mut pause, false);
                                for id in ids {
                                    store.open(&mut worker, stored_table(&schema, id)?, id)?;
                                }
                                Ok(())
                            })();
                            let _ = reply.send(result);
                            continue;
                        }
                        ReplayWork::Apply(rows, reply) => (rows, reply),
                        ReplayWork::Bootstrap(application, allow, reply) => {
                            let result = weak
                                .upgrade()
                                .ok_or_else(|| storage("shard store stopped"))
                                .and_then(|store| {
                                    seed::export(&store, &mut worker, &*application, allow)
                                });
                            let _ = reply.send(result);
                            continue;
                        }
                    };
                    let result = (|| {
                        let store = weak
                            .upgrade()
                            .ok_or_else(|| storage("shard store stopped"))?;
                        #[cfg(all(test, feature = "rocksdb-engine"))]
                        startup::with_store(&mut pause, true);
                        for row in rows {
                            let key = stored_table(&schema, row.table)?;
                            let table = store.open(&mut worker, key, row.table)?;
                            if row.commit_time.is_zero() {
                                if let Some(value) = row.value {
                                    let mut transaction = worker.begin().map_err(engine)?;
                                    match transaction.get(&table.tree, &row.key).map_err(engine)? {
                                        None => transaction
                                            .put(&table.tree, &row.key, &value)
                                            .map_err(engine)?,
                                        Some(prior) if prior == value => {}
                                        Some(_) => {
                                            return Err(ownership::corrupt(
                                                "checkpoint bootstrap value changed",
                                            ))
                                        }
                                    }
                                    transaction.commit().map_err(engine)?;
                                }
                            } else {
                                worker
                                    .replay(
                                        &table.tree,
                                        &row.key,
                                        row.value.as_deref(),
                                        row.commit_time,
                                    )
                                    .map_err(engine)?;
                            }
                        }
                        Ok(())
                    })();
                    let _ = reply.send(result);
                }
            })
            .map_err(storage)?;
        let replay = Self {
            sender: send,
            thread: Mutex::new(Some(thread)),
        };
        started.recv().map_err(storage)??;
        Ok(replay)
    }
    fn tables(&self, ids: Vec<u16>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let (send, receive) = mpsc::sync_channel(1);
        self.sender
            .send(ReplayWork::Tables(ids, send))
            .map_err(storage)?;
        receive.recv().map_err(storage)?
    }
    fn reset_accelerator(&self) -> Result<()> {
        let (send, receive) = mpsc::sync_channel(1);
        self.sender
            .send(ReplayWork::ResetAccelerator(send))
            .map_err(storage)?;
        receive.recv().map_err(storage)?
    }
    fn bootstrap(
        &self,
        application: Arc<dyn mako_storage_api::PersistentApplication>,
        allow: bool,
    ) -> Result<()> {
        let (reply, receive) = mpsc::sync_channel(1);
        self.sender
            .send(ReplayWork::Bootstrap(application, allow, reply))
            .map_err(storage)?;
        receive.recv().map_err(storage)?
    }
    fn apply(&self, rows: Vec<redo::Row>) -> Result<()> {
        let (send, recv) = mpsc::sync_channel(1);
        self.sender
            .send(ReplayWork::Apply(rows, send))
            .map_err(storage)?;
        recv.recv().map_err(storage)?
    }
    fn shutdown(&self) {
        if let Some(thread) = self.thread.lock().take() {
            let _ = self.sender.send(ReplayWork::Stop);
            let _ = thread.join();
        }
    }
}
impl Drop for Replay {
    fn drop(&mut self) {
        self.shutdown();
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingCommand {
    term: u64,
    bytes: Vec<u8>,
    vote: Option<MakoTimestamp>,
}
struct InternalWrite {
    transaction: Transaction,
    term: u64,
    resolving: bool,
    proposals: Vec<(u64, u64)>,
}
impl InternalWrite {
    fn can_resolve(&self, record: &Record) -> bool {
        record.transaction() == &self.transaction
            && matches!(
                record,
                Record::Decide {
                    outcome: journal::Outcome::Abort,
                    ..
                } | Record::Complete { .. }
            )
    }
}
#[derive(Default)]
struct Gate {
    active: usize,
    /// Historical attempts no longer participate in cleanup. They still
    /// own a fixed term until rollback, so a voluntary handoff drains them.
    handoff_readers: usize,
    /// Permanent once set. Assign only through `State::fail`.
    fault: Option<String>,
    pending: BTreeMap<(u64, u64), PendingCommand>,
    /// Volatile read barrier. A new process discards all snapshot leases.
    /// Only first votes are fenced, never replay or completion.
    closed: MakoTimestamp,
    materialization: materialization::Pending,
    history_pending: Option<u64>,
    // Only while a local journal allows the logical history cutoff to
    // run ahead of the durable row receipt. Cleared on handoff.
    journal_bound: bool,
}
#[derive(Default)]
struct Load {
    allow_import: bool,
    direct: bool,
}

struct State {
    direct: bool,
    owner: u32,
    durable_transactions: bool,
    gate: Mutex<Gate>,
    /// Live ownership across a change of authority. Mutate under the gate,
    /// then this lock. Readiness takes only this lock, so a leader challenge
    /// never waits for an unrelated disk flush. Never hold it across I/O.
    internal: Mutex<BTreeMap<TransactionId, InternalWrite>>,
    idle: parking_lot::Condvar,
    /// Nonblocking status for the entire host. A failed member fences every
    /// application sharing the same checkpoint and journal.
    faulted: Arc<AtomicBool>,
    persistent: Arc<dyn mako_storage_api::PersistentApplication>,
    /// Owner of the live rows and their locks, volatile when accelerated.
    engine: mako_storage_api::Database,
    index: Mutex<Index>,
    running: Option<sessions::Running>,
    history: Arc<crate::history::Registry>,
    // On a moving shard the range epoch outlives the ability to vote.
    // Track writer turnover separately so a routed scan cannot hold the
    // collector back after its registration expires.
    writer_epochs: Option<Arc<crate::epoch::EpochDomain>>,
    identity: Vec<u8>,
    accelerated: bool,
    limits: MaterializationOptions,
    replay: Replay,
    schema: Arc<Schema>,
}
impl State {
    /// Prepare the same state machine for a host or exclusive offline replay.
    /// No new transaction is admitted until the caller starts a host.
    fn prepare(
        store: &Arc<Store>,
        schema: Arc<Schema>,
        identity: Vec<u8>,
        persistent: Arc<dyn mako_storage_api::PersistentApplication>,
        limits: MaterializationOptions,
        load: Load,
        faulted: Arc<AtomicBool>,
    ) -> Result<Arc<Self>> {
        persistent.bind_identity(&identity).map_err(engine)?;
        let replay = Replay::start(store, schema.clone())?;
        let state = Arc::new(State {
            direct: load.direct,
            owner: store.owner,
            durable_transactions: persistent.durable(),
            index: Mutex::new(Index::default()),
            running: (schema.nodes == 1 && !store.migration).then(sessions::Running::default),
            history: store.history.clone(),
            writer_epochs: store.migration.then(Arc::default),
            identity,
            accelerated: store.database.persistent().is_none(),
            limits,
            gate: Mutex::new(Gate::default()),
            internal: Mutex::default(),
            idle: parking_lot::Condvar::new(),
            faulted,
            persistent,
            engine: store.database.clone(),
            replay,
            schema,
        });
        if state.accelerated && state.persistent.position().map_err(engine)?.index == 0 {
            state
                .replay
                .bootstrap(state.persistent.clone(), load.allow_import)?;
        }
        if state.persistent.pending_import().map_err(engine)?.is_some() {
            return Err(ownership::corrupt(
                "incomplete initial import needs its original source",
            ));
        }
        state.load_persistent()?;
        Ok(state)
    }
    fn load_persistent(&self) -> Result<()> {
        let application = &self.persistent;
        // In the accelerated path the bounded pending batch and its
        // predecessor may not yet be visible through the backing store.
        let keep = self.direct.then_some(if self.accelerated { self.limits.records + 1 } else { 1 });
        let index = Index::from_live(
            application,
            application.position().map_err(engine)?,
            self.owner,
            self.durable_transactions,
            self.running.is_some(),
            keep,
        )?;
        let ids = application
            .table_ids()
            .map_err(engine)?
            .into_iter()
            .map(stored_table_id)
            .collect::<Result<Vec<_>>>()?;
        self.replay.tables(ids.clone())?;
        if self.accelerated {
            for table in ids {
                let mut after = None;
                loop {
                    let page = application
                        .page(table, after.as_deref(), 256)
                        .map_err(engine)?;
                    if !page.end && page.rows.is_empty() {
                        return Err(ownership::corrupt("RocksDB recovery made no progress"));
                    }
                    let mut rows = Vec::new();
                    for row in page.rows {
                        if after.as_ref().is_some_and(|prior| prior >= &row.key) {
                            return Err(ownership::corrupt("RocksDB recovery key order"));
                        }
                        after = Some(row.key.clone());
                        rows.push(redo::Row {
                            table,
                            key: row.key,
                            value: row.value,
                            commit_time: row.commit_time,
                        });
                    }
                    self.replay.apply(rows)?;
                    if page.end {
                        break;
                    }
                }
            }
        }
        // Include empty/read-only transactions and retained prepares, whose
        // timestamps may exceed every materialized user row.
        if let Some(floor) = index.clock_floor {
            sto_core::clock::distributed::global_distributed().observe(floor);
        }
        index.check_history(application.history_evidence().map_err(engine)?)?;
        self.history.restore(index.history.record)?;
        *self.index.lock() = index;

        Ok(())
    }
    fn position(&self) -> Result<Position> {
        Ok(self.index.lock().position.into())
    }
    fn checkpoint_index(&self, path: &Path, p: Position) -> Result<Index> {
        let (position, metadata, mark) = self
            .persistent
            .checkpoint_metadata(
                path,
                crate::application::Position::from(p).into(),
                &self.identity,
            )
            .map_err(engine)?;
        let index = Index::from_metadata(
            metadata,
            position,
            self.owner,
            self.durable_transactions,
            self.running.is_some(),
        )
        .map_err(ownership::corrupt)?;
        index.check_history(mark)?;
        let live = self.index.lock();
        let image = index;
        if !crate::history::compatible(
            live.position.index, live.history.mark(), image.position.index, mark.0,
        ) || (mark.0 == live.history.mark() && image.history != live.history) {
            return Err(ownership::corrupt(
                "checkpoint regresses history cutoff or settings",
            ));
        }
        if image.position == live.position {
            // A sealed image can precede the collapse of the working copy.
            // Both spans are dense and include the cumulative head. Compare
            // the full overlap as well as all non-derived application state.
            let first = image.base.max(live.base);
            if !image.matches_range(&live, first, image.position.index)?
                || image.transactions != live.transactions
                || image.receipts != live.receipts
                || image.sessions != live.sessions
                || image.clock_floor != live.clock_floor
            {
                return Err(ownership::corrupt(
                    "checkpoint differs from the applied prefix",
                ));
            }
        }
        Ok(image)
    }
    fn transaction(&self, id: TransactionId) -> Result<Option<Entry>> {
        let index = self.index.lock();
        index.sessions.check_lookup(id)?;
        if let Some(running) = &self.running {
            running.check_read_prefix(id.incarnation, id.attempt)?;
        }
        Ok(index.transactions.get(&id).cloned())
    }
    fn transactions(&self) -> Result<Vec<Entry>> {
        Ok(self.index.lock().transactions.values().cloned().collect())
    }
    fn gateway_receipt(
        &self,
        session: sessions::SessionKey,
        request: &wire::GatewayRequest,
    ) -> Result<Option<wire::GatewayResponse>> {
        let index = self.index.lock();
        index.sessions.check_receipt(session, request)?;
        if let Some(running) = &self.running {
            running.check_read_prefix(session.id, request.sequence)?;
        }
        match index.receipts.get(&(request.client, request.sequence)) {
            Some(receipt) if &receipt.request == request => Ok(Some(receipt.response.clone())),
            Some(_) => Err(storage("gateway request identity reused")),
            None => Ok(None),
        }
    }
    fn ensure(&self, gate: &Gate) -> Result<()> {
        if let Some(error) = &gate.fault {
            Err(Error::new(ErrorCode::Unknown, error.clone()))
        } else if self.faulted.load(Ordering::Acquire) {
            Err(storage("another database in this group failed"))
        } else {
            Ok(())
        }
    }
    fn fail(&self, gate: &mut Gate, error: &Error) {
        gate.fault = Some(error.to_string());
        self.faulted.store(true, Ordering::Release);
    }

    fn recovering(&self, term: u64) -> bool {
        self.writer_epochs.is_some()
            && self
                .internal
                .lock()
                .values()
                .any(|w| w.resolving || w.term != term)
    }

    /// Only a still-retained, single-owner writer can publish a successor's
    /// completion on its original worker. Other active transactions still
    /// require recovery before accepting a foreign journal operation.
    fn retained_writer(
        &self,
        gate: &mut parking_lot::MutexGuard<'_, Gate>,
        record: &Record,
    ) -> Result<bool> {
        let internal = self.internal.lock();
        if let Some(write) = internal.get(&record.transaction().id) {
            if !write.can_resolve(record) {
                return Err(storage("unexpected record for a retained internal writer"));
            }
            return Ok(true);
        }
        if gate.active != internal.len() {
            return Err(changed_leader());
        }
        drop(internal);
        // A successor may start new work immediately after completing ours.
        // Let the old worker publish before replaying a later row update.
        if matches!(
            record,
            Record::Complete {
                outcome: journal::Outcome::Commit,
                ..
            }
        ) {
            self.wait_for_install(gate, true)?;
        }
        Ok(false)
    }

    fn apply_payload(
        &self,
        p: Position,
        shared: Position,
        entry: OrderedEntry<'_>,
        bytes: Option<&[u8]>,
        member: Option<u64>,
    ) -> Result<()> {
        let mut gate = self.gate.lock();
        let result = (|| {
            self.ensure(&gate)?;
            let Some(bytes) = bytes else {
                let mut index = self.index.lock();
                let fingerprint = index
                    .ordered_fingerprint(p.into(), shared, entry)
                    .map_err(ownership::corrupt)?;
                let change = index
                    .no_op(p.into(), fingerprint)
                    .map_err(ownership::corrupt)?;
                self.persist(&mut gate, index.position, &change)?;
                index.publish(change);
                return Ok(());
            };
            if let Some(command) = bytes.strip_prefix(crate::history::Retained::TAG) {
                if member.is_none() && (p != shared || entry.data() != Some(bytes)) {
                    return Err(ownership::corrupt("history command outside its database"));
                }
                return self.apply_history(&mut gate, p, shared, entry, command, member);
            }
            let command: JournalCommand = wire::decode(bytes).map_err(ownership::corrupt)?;
            if command.version != COMMAND_VERSION
                || command.incarnation == 0
                || command.sequence == 0
                || (self.running.is_some() && command.stamp.now_ms == 0)
            {
                return Err(ownership::corrupt("invalid transaction log record"));
            }
            let local = gate
                .pending
                .get(&(command.incarnation, command.sequence))
                .is_some_and(|pending| pending.bytes == bytes);
            let foreign = !local && gate.active != 0;
            let retained = match &command.operation {
                Operation::Record(record) if foreign => self.retained_writer(&mut gate, record)?,
                _ => false,
            };
            let mut index = self.index.lock();
            // Client preflight is separate. A pure validation failure in a
            // committed record cannot be fixed by retrying the disk read.
            let fingerprint = index.ordered_fingerprint(p.into(), shared, entry).map_err(ownership::corrupt)?;
            let change = match &command.operation {
                Operation::Record(record) => {
                    if record.transaction().durable != self.durable_transactions {
                        return Err(ownership::corrupt("invalid transaction log durability"));
                    }
                    if let Record::Prepare { rows, .. } = &**record {
                        for row in rows {
                            self.schema.key_for_log(row.table).map_err(ownership::corrupt)?;
                        }
                    }
                    index.journal(
                        p.into(),
                        fingerprint,
                        self.owner,
                        self.durable_transactions,
                        record,
                        command.stamp,
                    ).map_err(ownership::corrupt)?
                }
                Operation::Session(op) if self.running.is_some() => {
                    index.session_command(p.into(), fingerprint, shared.index, op, command.stamp).map_err(ownership::corrupt)?
                }
                _ => {
                    return Err(ownership::corrupt(
                        "session command on a multi-owner journal",
                    ))
                }
            };
            // A replacement leader may retire a completed number before our
            // worker released its rows. Fence before discarding its decision.
            if foreign
                && self
                    .running
                    .as_ref()
                    .is_some_and(|running| change.removes_participant(running))
            {
                return Err(changed_leader());
            }
            self.persist(&mut gate, index.position, &change)?;
            if self.accelerated && !local && !retained && !change.rows.is_empty() {
                self.replay.apply(change.rows.clone())?;
            }
            index.publish(change);
            if let Some(session) = command.operation.ends_session() {
                let running = self.running.as_ref().expect("session journal");
                if !index.sessions.live.contains_key(&session) {
                    running.removed(session);
                }
                running.end_expiry(session, p.term);
            }
            // A proposal waiter may have timed out. Release the owned Prepare
            // bytes on authenticated application even when no waiter remains.
            if local {
                gate.pending
                    .remove(&(command.incarnation, command.sequence));
            }

            Ok(())
        })();
        let result = result.and_then(|()| {
            if gate.materialization.full(self.limits) {
                self.flush_locked(&mut gate, self.position()?)?;
            }
            Ok(())
        });
        if let Err(error) = &result {
            self.fail(&mut gate, error);
        }
        result
    }
}
impl StateMachine for State {
    fn bind_local_journal(
        &self,
        sync: raft_host::SyncJournal,
    ) -> std::result::Result<bool, raft_host::HostError> {
        let bound = self
            .persistent
            .bind_local_journal(sync)
            .map_err(engine)
            .map_err(ownership::application_error)?;
        self.gate.lock().journal_bound = bound;
        Ok(bound)
    }

    fn flush_local(&self, retire: bool) -> std::result::Result<(), raft_host::HostError> {
        self.flush().map_err(ownership::application_error)?;
        self.persistent
            .flush_local(retire)
            .map_err(engine)
            .map_err(ownership::application_error)?;
        if retire {
            self.gate.lock().journal_bound = false;
        }
        Ok(())
    }

    fn complete_bootstrap(
        &self,
        journal: [u8; 32],
    ) -> std::result::Result<(), raft_host::HostError> {
        // The accelerated application can still have its first receipt in RAM.
        self.flush().map_err(ownership::application_error)?;
        self.persistent
            .complete_bootstrap(journal)
            .map_err(engine)
            .map_err(ownership::application_error)
    }

    fn applied_position(&self) -> std::result::Result<Position, String> {
        self.position().map_err(|error| error.to_string())
    }
    fn apply(&self, p: Position, bytes: Option<&[u8]>) -> std::result::Result<(), String> {
        self.apply_ordered(p, OrderedEntry::local(bytes))
            .map_err(|e| e.to_string())
    }
    fn apply_ordered(
        &self,
        p: Position,
        entry: OrderedEntry<'_>,
    ) -> std::result::Result<(), raft_host::HostError> {
        self.apply_payload(p, p, entry, entry.data(), None)
            .map_err(ownership::application_error)
    }
    fn reuses_materialized_tip(&self) -> bool {
        // history::publication(true, true, _) always returns Reuse.
        true
    }
    fn restore_checkpoint(
        &self,
        path: &Path,
        p: Position,
    ) -> std::result::Result<(), raft_host::HostError> {
        self.install_checkpoint(path, p, true)
            .map_err(ownership::application_error)
    }
    fn create_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        let mut gate = self.gate.lock();
        let result = (|| {
            self.ensure(&gate)?;

            if self.position()? != p {
                return Err(storage("checkpoint cut differs from applied prefix"));
            }
            self.flush_locked(&mut gate, p)?;
            let application = &self.persistent;
            let durable = application.position().map_err(engine)?;
            if !sto_core::protocol::verified::recovery::materialized_checkpoint(
                p.index,
                durable.index,
                p.term == durable.term,
            ) {
                return Err(storage("checkpoint does not cover applied prefix"));
            }
            application
                .create_checkpoint(path, crate::application::Position::from(p).into())
                .map_err(engine)
        })();
        result.map_err(|e| e.to_string())
    }
    fn seal_checkpoint(&self, path: &Path, p: Position, fingerprint: [u8; 32]) -> std::result::Result<(), String> {
        self.persistent.seal_checkpoint(path, crate::application::Position::from(p).into(), fingerprint)
            .map_err(|e| e.to_string())
    }
    fn validate_frozen(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        let image = self.checkpoint_index(path, p).map_err(|e| e.to_string())?;
        if image.base != p.index
            || !image.matches_range(&self.index.lock(), p.index, p.index).map_err(|e| e.to_string())?
        {
            return Err("frozen checkpoint receipt does not match the working prefix".into());
        }
        Ok(())
    }
    fn install_keys(&self) -> std::result::Result<Vec<[u8; 32]>, String> {
        Ok(self.install_key(0)?.into_iter().collect())
    }
    fn checkpoint_committed(&self, _: &Path, p: Position) -> std::result::Result<(), String> {
        if p.index == 0 { return Ok(()); }
        let gate = self.gate.lock();
        self.ensure(&gate).map_err(|e| e.to_string())?;
        let mut index = self.index.lock();
        let present = index.fingerprint(p.index).map_err(|e| e.to_string())?.is_some_and(|r| r.0 == p.term);
        if !raft_host::retention::collapse(index.base, p.index, index.position.index, p.index, present) {
            return Err("journal checkpoint outside materialized receipt history".into());
        }
        if index.base != p.index {
            self.persistent.compact_receipts(crate::application::Position::from(p).into())
                .map_err(|e| e.to_string())?;
            let retained = index.fingerprints.split_off(&p.index);
            let obsolete = std::mem::replace(&mut index.fingerprints, retained);
            index.base = p.index;
            let journal_bound = gate.journal_bound;
            drop(index);
            drop(gate);
            drop(obsolete);
            // A collector pass can precede the row flush that covers
            // its mark. Retry on the checkpoint worker before another
            // cut can compact more hot rows under the old history low.
            if journal_bound && !self.persistent.history_mark().0.is_zero() {
                self.persistent
                    .refresh_history()
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    fn validate_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.checkpoint_index(path, p)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn validate_origin(
        &self, path: &Path, p: Position, origin: [u8; 32], fingerprint: [u8; 32],
    ) -> std::result::Result<(), String> {
        self.recovery_origin(path, p, origin, fingerprint)
            .map_err(|e| e.to_string())
    }
    fn recovery_origin(
        &self,
        path: &Path,
        p: Position,
        origin: [u8; 32],
        fingerprint: [u8; 32],
    ) -> std::result::Result<(), raft_host::HostError> {
        let image = ownership::checkpoint(
            path,
            self.owner,
            self.durable_transactions,
            p,
            &self.identity,
            None,
        )
        .map_err(ownership::application_error)?;
        let stored = image
            .initial_state_id()
            .map_err(ownership::data_error)
            .map_err(ownership::application_error)?;
        if stored != origin {
            return Err(raft_host::HostError::Corruption(
                "application checkpoint baseline differs from Raft manifest".into(),
            ));
        }
        if ownership::receipt(&image, p.index).map_err(ownership::application_error)? != (p.term, fingerprint) {
            return Err(raft_host::HostError::Corruption("application checkpoint history differs from Raft manifest".into()));
        }
        Ok(())
    }
    fn publish_checkpoint(&self, path: &Path, p: Position) -> std::result::Result<(), String> {
        self.publish(path, p).map_err(|error| error.to_string())
    }
}
impl State {
    fn install_key(&self, id: u64) -> std::result::Result<Option<[u8; 32]>, String> {
        self.flush().map_err(|e| e.to_string())?;
        let index = self.index.lock();
        let p: Position = index.position.into();
        if p.index == 0 {
            return Ok(None);
        }
        let digest = rebuild::prefix(&index, p).map_err(|e| e.to_string())?;
        Ok(Some(raft_host::install_key(id, p, digest)))
    }

    fn publish(&self, path: &Path, p: Position) -> Result<()> {
        self.install_checkpoint(path, p, false)
    }

    fn install_checkpoint(&self, path: &Path, p: Position, restoring: bool) -> Result<()> {
        let mut gate = self.gate.lock();
        let result = (|| {
            self.ensure(&gate)?;
            let image = self.checkpoint_index(path, p)?;
            // The first learner starts Raft on the live direct writer. At
            // the exact tip restore keeps its generation and snapshot leases.
            // Authenticate once under the gate, including the history receipt.
            // Received images still go through normal publication.
            use sto_rocksdb::history::Publication;
            let publication = sto_rocksdb::history::publication(
                restoring,
                image.position == self.index.lock().position,
                self.accelerated,
            );
            if publication == Publication::Reuse {
                return Ok(());
            }
            // A new generation replaces the worker's row store even
            // if only unrelated transactions advanced the prefix. A rising
            // cutoff also implies a newer prefix (checked by checkpoint_index).
            if image.position.index > self.position()?.index {
                self.wait_for_install(&mut gate, true)?;
            }
            if gate.active != 0 {
                return Err(storage(
                    "snapshot publication with active transactions requires recovery",
                ));
            }
            self.persistent
                .publish_checkpoint(path, crate::application::Position::from(p).into())
                .map_err(engine)?;
            gate.materialization.clear();
            if publication == Publication::Rebuild {
                self.replay.reset_accelerator()?;
            }
            self.load_persistent()?;
            // No local permits survived this replacement. A snapshot may
            // cover a timed-out Prepare without its apply callback. Any
            // remaining suffix must replay against the restored generation.
            gate.pending.clear();
            gate.history_pending = None;
            Ok(())
        })();
        if let Err(error) = &result {
            self.fail(&mut gate, error);
        }
        result
    }
}
/// Both modes submit identical commands and apply them through the same state machine.
#[doc(hidden)]
pub enum Mode {
    Local(raft_host::LocalConfig),
    Raft(raft_host::Config),
}
impl From<raft_host::LocalConfig> for Mode {
    fn from(config: raft_host::LocalConfig) -> Self {
        Self::Local(config)
    }
}
impl From<raft_host::Config> for Mode {
    fn from(config: raft_host::Config) -> Self {
        Self::Raft(config)
    }
}

/// Single-disk RocksDB transaction log.
pub type LocalLog = Log<raft_host::LocalConfig>;
/// Raft-replicated RocksDB transaction log.
pub type ReplicatedLog = Log<raft_host::Config>;
pub use sto_core::protocol::journal::MemoryLog;

#[derive(Clone)]
enum Driver {
    Local(raft_host::LocalHost),
    Raft(Host),
}
impl Driver {
    fn start(
        config: Mode,
        initial_state: [u8; 32],
        machine: Arc<dyn StateMachine>,
        placement: &JournalPlacement,
        binding: raft_host::JournalBinding,
    ) -> Result<(Self, Option<u64>)> {
        Ok(match config {
            Mode::Raft(mut config) => {
                config.initial_state = initial_state;
                config.create = binding.creating();
                let driver = if config.group == 0 && config.namespace.is_some() {
                    Driver::Local(raft_host::LocalHost::start_singleton(
                        config, machine, placement, Some(binding),
                    ).map_err(ownership::host_error)?)
                } else {
                    Driver::Raft(Host::start_bound(config, machine, placement, Some(binding))
                        .map_err(ownership::host_error)?)
                };
                let group = driver.status().group;
                (driver, Some(group))
            }
            Mode::Local(mut config) => {
                config.initial_state = initial_state;
                config.create = binding.creating();
                (
                    Driver::Local(
                        raft_host::LocalHost::start_bound(
                            config,
                            machine,
                            placement,
                            Some(binding),
                        )
                        .map_err(ownership::host_error)?,
                    ),
                    None,
                )
            }
        })
    }

    fn raft(&self) -> Option<&Host> {
        match self {
            Self::Local(local) => local.raft(),
            Self::Raft(host) => Some(host),
        }
    }
    fn status(&self) -> raft_host::Status {
        match self {
            Self::Local(host) => host.status(),
            Self::Raft(host) => host.status(),
        }
    }
    fn leader_term(&self) -> Option<u64> {
        match self {
            Self::Local(host) => host.leader_term(),
            Self::Raft(host) => host.leader_term(),
        }
    }
    fn propose(
        &self,
        term: u64,
        bytes: Vec<u8>,
        local_transaction: bool,
    ) -> std::result::Result<raft_host::Proposal, raft_host::AdmissionError> {
        match self {
            Self::Local(host) if local_transaction => host.propose_transaction(term, bytes),
            Self::Local(host) => host.propose(term, bytes),
            Self::Raft(host) => host.propose(term, bytes),
        }
    }
    fn read_barrier(
        &self,
        term: u64,
        timeout: Duration,
    ) -> std::result::Result<Position, raft_host::HostError> {
        match self {
            Self::Local(host) => host.read_barrier(term, timeout),
            Self::Raft(host) => host.read_barrier(term, timeout),
        }
    }
    fn shutdown(&self) {
        match self {
            Self::Local(host) => host.shutdown(),
            Self::Raft(host) => host.shutdown(),
        }
    }
}
enum Scope {
    Single(rebuild::Source),
    #[cfg(feature = "rocksdb-engine")]
    Database(u64),
}
struct Binding {
    host: Driver,
    scope: Scope,
    state: Arc<State>,
    group: Option<u64>,
    flusher: Mutex<Option<materialization::Flusher>>,
    expiry: Mutex<Option<Arc<session::Timer>>>,
}
pub(crate) enum ExpiryStart {
    WithDriver,
    AfterListener,
}

pub(crate) struct Backing {
    pub application: Arc<dyn mako_storage_api::PersistentApplication>,
    pub checked: Option<raft_host::JournalBinding>,
    pub expiry_start: ExpiryStart,
}

struct TimedOutHandoff {
    task: JoinHandle<()>,
    // A successful cancellation guarantees no submission. Let the next
    // attempt wait for the guards to drop using its own time budget.
    cancelled: Option<mpsc::Receiver<Result<()>>>,
}

/// Shared implementation behind the typed local and replicated logs.
pub struct Log<C> {
    backend: std::marker::PhantomData<fn() -> C>,
    binding: OnceLock<Binding>,
    admission: RwLock<()>,
    // There can be only one transfer. Shutdown also joins a transfer that
    // outlived its caller's deadline before closing either driver.
    handoff: Mutex<Option<TimedOutHandoff>>,
    placement: JournalPlacement,
    timeout: Duration,
    incarnation: u64,
    next: AtomicU64,
    #[cfg(feature = "test-hooks")]
    isolate_next: AtomicBool,
    #[cfg(feature = "test-hooks")]
    before_close: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(feature = "test-hooks")]
    after_session_admission: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl<C: Into<Mode>> Log<C> {
    pub fn new(timeout: Duration) -> Result<Arc<Self>> {
        Self::with_placement(timeout, &JournalPlacement::Local)
    }
    /// The caller scopes this journal independently of the application.
    pub fn with_placement(timeout: Duration, placement: &JournalPlacement) -> Result<Arc<Self>> {
        if timeout.is_zero() {
            return Err(storage("zero log deadline"));
        }
        let mut nonce = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut nonce))
            .map_err(storage)?;
        Ok(Arc::new(Self {
            backend: std::marker::PhantomData,
            binding: OnceLock::new(),
            admission: RwLock::new(()),
            handoff: Mutex::new(None),
            placement: placement.clone(),
            timeout,
            incarnation: u64::from_ne_bytes(nonce).max(1),
            next: AtomicU64::new(1),
            #[cfg(feature = "test-hooks")]
            isolate_next: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            before_close: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            after_session_admission: Mutex::new(None),
        }))
    }
    /// Break quorum between a successful admission barrier and the append.
    #[cfg(feature = "test-hooks")]
    pub fn isolate_next_proposal(&self) {
        self.isolate_next.store(true, Ordering::Release);
    }
    /// Run once after the authority barrier and before reserving a close.
    #[cfg(feature = "test-hooks")]
    pub fn before_next_close(&self, run: impl FnOnce() + Send + 'static) {
        *self.before_close.lock() = Some(Box::new(run));
    }
    /// Pause a gateway lookup or an idle abort after its authority barrier.
    #[cfg(feature = "test-hooks")]
    pub fn after_next_session_admission(&self, run: impl FnOnce() + Send + 'static) {
        *self.after_session_admission.lock() = Some(Box::new(run));
    }
    #[cfg(feature = "test-hooks")]
    pub fn pending_bytes(&self) -> usize {
        let state = &self.binding.get().expect("started").state;
        state
            .gate
            .lock()
            .pending
            .values()
            .map(|p| p.bytes.len())
            .sum()
    }
    pub fn start_engine(
        &self,
        config: C,
        store: &Arc<Store>,
        schema: Arc<Schema>,
        identity: Vec<u8>,
    ) -> Result<()> {
        self.start_backing(
            config,
            store,
            schema,
            identity,
            None,
            MaterializationOptions::default(),
        )
    }
    /// Use a shared RocksDB data directory with either transaction adapter.
    pub fn start_materialized(
        &self,
        config: C,
        store: &Arc<Store>,
        schema: Arc<Schema>,
        identity: Vec<u8>,
        backing: Arc<dyn mako_storage_api::PersistentApplication>,
        limits: MaterializationOptions,
    ) -> Result<()> {
        let backing = Backing {
            application: backing,
            checked: None,
            expiry_start: ExpiryStart::WithDriver,
        };
        self.start_backing(config, store, schema, identity, Some(backing), limits)
    }
    pub(crate) fn start_backing(
        &self,
        config: C,
        store: &Arc<Store>,
        schema: Arc<Schema>,
        identity: Vec<u8>,
        backing: Option<Backing>,
        limits: MaterializationOptions,
    ) -> Result<()> {
        // Serialize installation of the binding and the Store's Raft handle.
        // A failed attempt must leave both slots available to the caller.
        let _opening = self.admission.write();
        if self.binding.get().is_some() {
            return Err(storage("transaction log already started"));
        }
        let mut config = config.into();
        let sync_writes = match &config {
            Mode::Local(config) => config.sync_writes,
            Mode::Raft(config) => config.sync_writes,
        };
        let limits = limits.validate()?;
        // The caller can preload a working engine independently of its
        // backing. Check it before creating the implicit data directory or
        // assigning an existing backing to this journal. bind checks the
        // persistent image itself under the lease.
        if ownership::joining(&config)
            && backing
                .as_ref()
                .map(|b| b.application.position().map_err(engine))
                .transpose()?
                .is_none_or(|p| p.index == 0)
        {
            match store.database.persistent() {
                Some(working) if backing.is_some() => ownership::require_empty(&*working)?,
                Some(_) => {} // This engine is itself the backing.
                None => seed::require_empty(store)?,
            }
        }
        let Backing {
            application: persistent,
            checked,
            expiry_start,
        } = match backing.or_else(|| {
            store.database.persistent().map(|application| Backing {
                application,
                checked: None,
                expiry_start: ExpiryStart::WithDriver,
            })
        }) {
            Some(backing) => backing,
            None => {
                let data = match &config {
                    Mode::Local(c) => &c.directory,
                    Mode::Raft(c) => &c.directory,
                }
                .with_extension("data");
                let open = ownership::inspect(
                    ownership::Request::Startup(&mut config),
                    &self.placement,
                    &data,
                    &sto_rocksdb::Placement::Local,
                    store.owner,
                    &schema,
                    &identity,
                )?;
                let (db, checked) = open.database(
                    store.owner,
                    sync_writes,
                    None,
                    sto_rocksdb::Placement::Local,
                )?;
                Backing {
                    application: mako_storage_rocksdb::wrap_backing(db),
                    checked,
                    expiry_start: ExpiryStart::WithDriver,
                }
            }
        };
        // Clones share the native LOCK and may use different Log instances.
        // Hold a separate, nonblocking controller lease until the binding has
        // been installed or all local startup state has been dropped.
        let lease = std::fs::File::open(sto_rocksdb::control_path(persistent.data_path()))
            .map_err(storage)?;
        lease
            .try_lock()
            .map_err(|e| ownership::journal_error(e.into()))?;
        if persistent.durable() != sync_writes {
            return Err(storage("data engine and log durability policies differ"));
        }
        let binding = ownership::bind(
            &mut config,
            &self.placement,
            checked,
            &persistent,
            store,
            &schema,
            &identity,
        )?;
        let recovery = rebuild::Source::new(&config, store.owner);
        let state = State::prepare(
            store,
            schema,
            identity,
            persistent,
            limits,
            Load {
                allow_import: binding.creating() && !ownership::joining(&config),
                direct: binding.direct(),
            },
            Default::default(),
        )?;
        if ownership::joining(&config) && state.persistent.position().map_err(engine)?.index == 0 {
            ownership::require_empty(&*state.persistent)?;
        }
        let initial_state = state.persistent.initial_state_id().map_err(engine)?;
        #[cfg(all(test, feature = "rocksdb-engine"))]
        startup::before_driver();
        let (host, group) = Driver::start(
            config,
            initial_state,
            state.clone(),
            &self.placement,
            binding,
        )?;
        // Keep the only driver handle local until every fallible startup
        // check is done. On error its last drop joins the group thread and
        // closes the journal, even when the caller retains the Store.
        let application = &state.persistent;
        let position = application.position();
        #[cfg(all(test, feature = "rocksdb-engine"))]
        let position = startup::position(position);
        let materialized = position.map_err(engine)?.index;
        let status = host.status();
        if sto_core::protocol::verified::recovery::materialized_replay(
            materialized,
            status.committed.index,
        )
        .is_none()
        {
            host.shutdown();
            return Err(storage("RocksDB image exceeds committed log"));
        }

        let flusher = if state.accelerated {
            Some(materialization::Flusher::start(&state)?)
        } else {
            None
        };
        // A bare engine has no listener phase. Keep this start fallible
        // before attaching either of the caller's one-time handles.
        let expiry = (matches!(expiry_start, ExpiryStart::WithDriver) && state.running.is_some())
            .then(|| session::Timer::start([&store.log]))
            .transpose()?;
        if let Some(host) = host.raft() {
            store
                .raft
                .set(host.clone())
                .map_err(|_| storage("Raft control already attached"))?;
        }
        self.binding
            .set(Binding {
                host,
                scope: Scope::Single(recovery),
                state,
                group,
                flusher: Mutex::new(flusher),
                expiry: Mutex::new(expiry),
            })
            .map_err(|_| storage("transaction log already started"))
    }
    pub fn status(&self) -> Result<raft_host::Status> {
        self.binding
            .get()
            .map(|binding| binding.host.status())
            .ok_or_else(|| storage("log not started"))
    }
    pub(crate) fn local_host(&self) -> Option<&raft_host::LocalHost> {
        match &self.binding.get()?.host {
            Driver::Local(host) => Some(host),
            Driver::Raft(_) => None,
        }
    }
    /// Resolve a cut within a single-journal transaction before opening
    /// admission. Replicated and multi-owner recovery keeps its own driver.
    pub(crate) fn recover_local(
        &self,
        store: &Arc<Store>,
        network: &Arc<crate::rpc::Network>,
    ) -> Result<()> {
        let Some(host) = self.local_host().filter(|h| h.unforced_writes()) else {
            return Ok(());
        };
        let binding = self.binding.get().expect("local host has a binding");
        let unfinished: Vec<_> = binding
            .state
            .index
            .lock()
            .transactions
            .values()
            .filter(|e| e.begun && e.participant.as_ref().is_none_or(|p| p.outcome.is_none()))
            .map(|e| e.transaction.clone())
            .collect();
        for transaction in &unfinished {
            // The surviving Prepare may itself have filled the journal.
            // Join or finish the due cut before ordering the decision and
            // completion. The selected image retains the pending intent.
            if host.status().log.due() {
                host.checkpoint().map_err(ownership::host_error)?;
            }
            crate::prepared::recover_local(store, network.clone(), transaction)?;
        }
        if !unfinished.is_empty() {
            host.sync_wal().map_err(ownership::host_error)?;
        }
        Ok(())
    }
    pub fn host(&self) -> Result<&Host> {
        self.binding
            .get()
            .and_then(|binding| binding.host.raft())
            .ok_or_else(|| storage("Raft is not configured or started"))
    }
    /// Order a new byte threshold for this journal, including all of its
    /// member databases. The effective value survives a driver handoff.
    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<()> {
        if limit == 0 {
            return Err(Error::new(ErrorCode::Invalid, "checkpoint bytes must be positive"));
        }
        let _admission = self.admission.read();
        let binding = self.binding.get().ok_or_else(|| storage("log not started"))?;
        match &binding.host {
            Driver::Local(host) => host.set_checkpoint_bytes(limit),
            Driver::Raft(host) => host.set_checkpoint_bytes(limit),
        }.map_err(ownership::setting_error)
    }
    /// Checkpoint the applied engine/protocol cut and durably retire its log
    /// prefix. Failure does not authorize discarding any recovery artifact.
    pub fn checkpoint(&self) -> Result<Position> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?;
        match &binding.host {
            Driver::Local(host) => host.checkpoint(),
            Driver::Raft(host) => host.checkpoint(),
        }
        .map_err(|error| match error {
            raft_host::HostError::Busy(message) => Error::new(ErrorCode::Busy, message),
            other => storage(other),
        })
    }
    pub fn health(&self) -> Result<()> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?;
        // A checkpoint may hold the gate through a disk sync. The shared
        // flag publishes any failure, including a fault on this member.
        if binding.state.faulted.load(Ordering::Acquire) {
            binding.state.ensure(&binding.state.gate.lock())?;
        }
        if let Some(failure) = binding.host.status().failure {
            return Err(storage(failure));
        }
        Ok(())
    }
    pub fn shutdown(&self) {
        if let Some(previous) = self.handoff.lock().take() {
            let _ = previous.task.join();
        }
        if let Some(binding) = self.binding.get() {
            let expiry = binding.expiry.lock().take();
            if let Some(timer) = &expiry {
                // Stop scheduling expiry on the shared host. Its shutdown
                // releases any outstanding barrier or proposal wait.
                timer.request_stop();
            }
            binding.host.shutdown();
            if let Some(timer) = expiry {
                timer.join();
            }
            binding.flusher.lock().take();
            let _ = binding.state.flush();
            // A stopped node can still own the state. Release the replay
            // worker and its attached database worker before returning.
            binding.state.replay.shutdown();
        }
    }
    /// Flush committed effects without changing the transaction decision or log retention.
    pub fn flush(&self) -> Result<()> {
        self.binding
            .get()
            .ok_or_else(|| storage("log not started"))?
            .state
            .flush()
    }
    pub fn materialized_position(&self) -> Result<Position> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        binding
            .state
            .persistent
            .position()
            .map(|p| Position {
                index: p.index,
                term: p.term,
            })
            .map_err(engine)
    }
}
impl Log<Mode> {
    pub(crate) fn start_expiry(&self, store: &Store) -> Result<()> {
        let binding = self.binding.get().ok_or_else(|| storage("log not started"))?;
        if binding.state.running.is_some() {
            *binding.expiry.lock() = Some(session::Timer::start([&store.log])?);
        }
        Ok(())
    }

    pub(crate) fn add_first_learner(
        self: &Arc<Self>,
        store: &Arc<Store>,
        term: u64,
        index: u64,
        learner: raft_host::Peer,
        deadline: Instant,
    ) -> Result<()> {
        let mut worker = self
            .handoff
            .try_lock_until(deadline)
            .ok_or_else(add_expired)?;
        let remaining = || deadline.saturating_duration_since(Instant::now());
        if let Some(previous) = worker.as_ref() {
            if let Some(cancelled) = &previous.cancelled {
                if let Err(mpsc::RecvTimeoutError::Timeout) = cancelled.recv_timeout(remaining()) {
                    return Err(add_expired());
                }
            } else if !previous.task.is_finished() {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "earlier first learner change still in progress, this request was not submitted",
                ));
            }
        }
        if let Some(previous) = worker.take() {
            let _ = previous.task.join();
        }
        if remaining().is_zero() {
            return Err(add_expired());
        }
        // Shutdown fences the store before taking this lock and joining us.
        // Use published faults here. The worker checks the gate under deadline.
        if !store.replica_status().healthy {
            return Err(Error::new(ErrorCode::Fatal, "replica requires recovery"));
        }
        let limit = Arc::new(raft_host::HandoffDeadline::new(deadline));
        let claim = limit.clone();
        let log = self.clone();
        let store = store.clone();
        let (reply, result) = mpsc::sync_channel(1);
        let task = std::thread::Builder::new()
            .name("mako-first-learner".into())
            .spawn(move || {
                let outcome = log.transfer(&store, term, index, learner, deadline, claim);
                let _ = reply.send(outcome);
            })
            .map_err(storage)?;
        match result.recv_timeout(remaining()) {
            Ok(outcome) => {
                let _ = task.join();
                outcome
            }
            Err(_) => {
                let cancelled = limit.cancel();
                *worker = Some(TimedOutHandoff {
                    task,
                    cancelled: cancelled.then_some(result),
                });
                if cancelled {
                    Err(add_expired())
                } else {
                    Err(Error::new(
                        ErrorCode::Unknown,
                        "first learner may have been added, inspect committed membership before retrying",
                    ))
                }
            }
        }
    }

    /// The worker pins journal ownership and pauses admission until replay
    /// finishes. Replay needs the state gate, so release it first.
    fn transfer(
        &self,
        store: &Store,
        term: u64,
        index: u64,
        learner: raft_host::Peer,
        deadline: Instant,
        claim: Arc<raft_host::HandoffDeadline>,
    ) -> Result<()> {
        let remaining = || deadline.saturating_duration_since(Instant::now());
        let binding = self.binding.get().ok_or_else(|| storage("log not started"))?;
        if !matches!(binding.scope, Scope::Single(_)) {
            return Err(Error::new(ErrorCode::Invalid, "first add requires a standalone database"));
        }
        let Driver::Local(local) = &binding.host else {
            return Err(Error::new(ErrorCode::Invalid, "expected a singleton log"));
        };
        let endpoint = store.endpoint.read().clone()
            .ok_or_else(|| storage("no local transaction endpoint"))?;
        let endpoint = crate::rpc::advertised(&endpoint)?;
        let mut listen = endpoint
            .parse::<std::net::SocketAddrV4>()
            .map_err(|e| Error::new(ErrorCode::Invalid, e.to_string()))?;
        listen.set_port(0);
        let _owner = store
            .journal_owner
            .try_write_until(deadline)
            .ok_or_else(add_expired)?;
        let _coordinators = store
            .coordinators
            .try_write_until(deadline)
            .ok_or_else(add_expired)?;
        let _admission = loop {
            if remaining().is_zero() {
                return Err(add_expired());
            }
            let exclusive = self
                .admission
                .try_write_until(deadline)
                .ok_or_else(add_expired)?;
            let gate = binding
                .state
                .gate
                .try_lock_until(deadline)
                .ok_or_else(add_expired)?;
            binding.state.ensure(&gate)?;
            if gate.active == 0
                && gate.handoff_readers == 0
                && gate.pending.is_empty()
                && gate.history_pending.is_none()
            {
                break exclusive;
            }
            drop(gate);
            drop(exclusive);
            std::thread::sleep(Duration::from_millis(1).min(remaining()));
        };
        if remaining().is_zero() {
            return Err(add_expired());
        }
        let host = local
            .transfer(
                term,
                index,
                listen.to_string(),
                endpoint,
                learner,
                Some(claim),
            )
            .map_err(|e| match e {
                raft_host::HostError::Timeout => add_expired(),
                raft_host::HostError::Unknown => Error::new(ErrorCode::Unknown, "first learner outcome unknown, reopen and inspect membership"),
                raft_host::HostError::NotLeader => Error::new(ErrorCode::RouteChanged, "singleton authority changed"),
                raft_host::HostError::Unavailable(message) => Error::new(ErrorCode::Invalid, message),
                e => ownership::host_error(e),
            })?;
        store
            .raft
            .set(host.clone())
            .map_err(|_| storage("Raft control already attached"))?;
        let joined = host.status().term;
        host.read_barrier(joined, remaining()).map_err(|e| {
            Error::new(
                ErrorCode::Unknown,
                format!("learner committed, waiting for Raft authority: {e}"),
            )
        })?;
        binding.state.history.handoff(term, joined);
        Ok(())
    }
}

fn add_expired() -> Error {
    Error::new(
        ErrorCode::Busy,
        "first learner deadline expired, change not submitted",
    )
}

struct Permit {
    state: Arc<State>,
    host: Driver,
    term: u64,
    internal: Option<TransactionId>,
    historical: bool,
    writer: Option<crate::epoch::Pin>,
}
impl CommitPermit for Permit {
    fn own_internal(&mut self, transaction: &Transaction) -> Result<()> {
        transaction.validate()?;
        let gate = self.state.gate.lock();
        self.state.ensure(&gate)?;
        if self.historical
            || self.internal.is_some()
            || self.state.writer_epochs.is_none()
            || transaction.id.coordinator != self.state.owner
            || transaction.id.worker < u32::MAX - 2
            || transaction.id.token != [0; 2]
            || transaction.members.len() != 1
            || self.state.internal.lock().contains_key(&transaction.id)
            || self
                .state
                .index
                .lock()
                .transactions
                .contains_key(&transaction.id)
        {
            return Err(storage("invalid internal transaction ownership"));
        }
        self.internal = Some(transaction.id);
        self.state.internal.lock().insert(
            transaction.id,
            InternalWrite {
                transaction: transaction.clone(),
                term: self.term,
                resolving: false,
                proposals: Vec::new(),
            },
        );
        Ok(())
    }
    fn internal_entry(&self) -> Result<Option<Entry>> {
        let id = self
            .internal
            .ok_or_else(|| storage("no internal transaction"))?;
        let gate = self.state.gate.lock();
        self.state.ensure(&gate)?;
        let index = self.state.index.lock();
        let mut internal = self.state.internal.lock();
        let write = internal.get_mut(&id).expect("live internal permit");
        write.resolving = true;
        // A timeout and even a new leader flag leave the old suffix in
        // doubt. Wait for exact application, definitive discard, or an
        // applied higher term, which cannot be followed by an older command.
        if write.proposals.iter().any(|key| {
            gate.pending
                .get(key)
                .is_some_and(|p| p.term >= index.position.term)
        }) {
            return Err(Error::new(ErrorCode::Busy, "internal proposal outstanding"));
        }
        drop(internal);
        Ok(index.transactions.get(&id).cloned())
    }
    fn check_read_time(&self, at: MakoTimestamp) -> Result<()> {
        // The locked read has no first vote. Apply both of its time checks
        // under the same gate without publishing a pending proposal.
        {
            let gate = self.state.gate.lock();
            self.state.ensure(&gate)?;
            let cutoff = self.state.index.lock().history.record.cutoff;
            if !sto_rocksdb::history::above_cutoff(cutoff.max(gate.closed), at) {
                return Err(Error::new(ErrorCode::Conflict, "read time already closed"));
            }
        }
        self.check()
    }
    fn close_history(&self, at: MakoTimestamp) -> Result<()> {
        self.close_sharded_history(at)
    }
    fn historical(&mut self) {
        if !self.historical && self.internal.is_none() {
            let mut gate = self.state.gate.lock();
            gate.handoff_readers += 1;
            self.release_active(&mut gate);
            self.writer.take();
            self.historical = true;
        }
    }
    fn authority(&self) -> Option<u64> {
        Some(self.term)
    }
    fn check(&self) -> Result<()> {
        let gate = self.state.gate.lock();
        self.state.ensure(&gate)?;
        let recovering = self.internal.is_none() && self.state.recovering(self.term);
        drop(gate);
        if self.host.leader_term() != Some(self.term) {
            Err(Error::new(
                ErrorCode::RouteChanged,
                "transaction log authority changed",
            ))
        } else if recovering {
            Err(Error::new(ErrorCode::Busy, "internal write resolving"))
        } else {
            Ok(())
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut gate = self.state.gate.lock();
        if let Some(id) = self.internal {
            self.state.internal.lock().remove(&id);
        }
        if self.historical {
            gate.handoff_readers -= 1;
        } else {
            self.release_active(&mut gate);
        }
    }
}
impl Permit {
    fn release_active(&self, gate: &mut Gate) {
        gate.active -= 1;
        if gate.active == 0 {
            self.state.idle.notify_all();
        }
    }
}
impl<C: Into<Mode>> CommitLog for Log<C> {
    fn sync_wal(&self) -> Result<()> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        match &binding.host {
            Driver::Local(host) => host.sync_wal().map_err(ownership::host_error),
            Driver::Raft(_) => Ok(()),
        }
    }

    fn sessions(&self) -> Option<&dyn Sessions> {
        self.binding.get()?.state.running.as_ref()?;
        Some(self)
    }
    fn history(&self, change: Option<wire::HistoryOptions>) -> Result<wire::HistoryStatus> {
        if let Some(options) = change {
            self.propose_history(self.history_barrier()?, Some(options))?;
        }
        self.history_status().map(|(status, _)| status)
    }
    fn storage_property(&self, name: &str) -> Result<Option<u64>> {
        self.health()?;
        self.binding
            .get()
            .ok_or_else(|| storage("log not started"))?
            .state
            .persistent
            .property_int_value(name)
            .map_err(engine)
    }
    fn snapshot_get(
        &self,
        table: u16,
        key: &[u8],
        at: sto_core::clock::MakoTimestamp,
    ) -> Result<Option<Vec<u8>>> {
        self.flush()?;
        self.binding
            .get()
            .ok_or_else(|| storage("log not started"))?
            .state
            .persistent
            .snapshot_get(table, key, at)
            .map(|row| row.value)
            .map_err(engine)
    }
    fn snapshot_scan(
        &self,
        table: u16,
        lower: wire::Bound,
        upper: wire::Bound,
        reverse: bool,
        limit: usize,
        at: sto_core::clock::MakoTimestamp,
    ) -> Result<Vec<wire::Row>> {
        self.flush()?;
        Ok(self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?
            .state
            .persistent
            .snapshot_scan(table, lower.as_ref(), upper.as_ref(), reverse, limit, at)
            .map_err(engine)?
            .into_iter()
            .map(|row| wire::Row {
                key: row.key,
                value: row.value,
                commit_time: row.commit_time,
            })
            .collect())
    }

    fn apply_at(&self, record: &Record, term: u64) -> Result<Entry> {
        let result = self.apply_record(record, Some(term));
        #[cfg(all(test, feature = "rocksdb-engine"))]
        let result = result.and_then(|entry| internal_tests::reply(record).map(|()| entry));
        // Prepare can lose its reply before the driver attempts Abort.
        // Close admission throughout that interval, even in the same term.
        if matches!(&result, Err(error) if error.code == ErrorCode::Unknown) {
            if let Some(binding) = self.binding.get() {
                let _gate = binding.state.gate.lock();
                if let Some(write) = binding
                    .state
                    .internal
                    .lock()
                    .get_mut(&record.transaction().id)
                {
                    write.resolving = true;
                }
            }
        }
        result
    }
    fn persistent(&self) -> bool {
        true
    }
    fn checkpoint(&self) -> Result<(u64, u64)> {
        Log::checkpoint(self).map(|p| (p.index, p.term))
    }
    fn publish(&self, _id: TransactionId, effect: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?;
        let mut gate = binding.state.gate.lock();
        binding.state.ensure(&gate)?;
        match effect() {
            Ok(()) => Ok(()),
            Err(error) => {
                binding.state.fail(&mut gate, &error);
                Err(error)
            }
        }
    }

    fn ready(&self) -> bool {
        self.binding.get().is_some_and(|binding| {
            let status = binding.host.status();
            !binding.state.faulted.load(Ordering::Acquire)
                && status.healthy()
                && status.leader.is_some()
                && status.applied.index > 0
                && status.applied.term == status.term
                && !binding.state.recovering(status.term)
        })
    }
    fn health(&self) -> Result<()> {
        Log::health(self)
    }
    fn published_fault(&self) -> Option<&'static str> {
        let Some(binding) = self.binding.get() else {
            return Some("transaction log not started");
        };
        binding
            .state
            .faulted
            .load(Ordering::Acquire)
            .then_some("transaction log requires recovery")
    }
    fn shutdown(&self) {
        Log::shutdown(self);
    }
    fn replica_status(&self, owner: u32) -> wire::ReplicaStatus {
        let Some(binding) = self.binding.get() else {
            return wire::ReplicaStatus {
                owner,
                group: None,
                leader: false,
                term: 0,
                healthy: false,
                stalled: Some("transaction log not started".into()),
                durable_receipts: true,
                ..wire::ReplicaStatus::default()
            };
        };
        let status = binding.host.status();
        let fault = self.published_fault();
        let healthy = status.healthy() && fault.is_none();
        wire::ReplicaStatus {
            owner,
            group: binding.host.raft().map(|_| status.group).or(binding.group),
            leader: status.is_leader,
            leader_id: status.leader,
            leader_endpoint: status
                .membership
                .voters
                .iter()
                .find(|p| Some(p.id) == status.leader && !p.endpoint.is_empty())
                .map(|p| p.endpoint.clone()),
            endpoints: status
                .membership
                .voters
                .into_iter()
                .chain(status.membership.learners)
                .filter(|p| !p.endpoint.is_empty())
                .map(|p| p.endpoint)
                .collect(),
            term: status.term,
            healthy,
            contact_age_ms: status.contact_age_ms,
            stalled: status
                .failure
                .or(status.stalled)
                .or_else(|| fault.map(str::to_owned)),
            durable_receipts: true,
        }
    }
    fn retains_gateway_receipts(&self) -> bool {
        true
    }
    fn gateway_receipt_for(
        &self,
        session: sessions::SessionKey,
        request: &wire::GatewayRequest,
    ) -> Result<Option<wire::GatewayResponse>> {
        let (binding, term) = self.authority()?;
        let answer = binding.state.gateway_receipt(session, request)?;
        binding.leads(&binding.state.gate.lock(), term)?;
        Ok(answer)
    }
    fn append_gateway(
        &self,
        _bytes: &[u8],
        _commit_time: CommitTime,
        _receipt: &wire::GatewayReceipt,
    ) -> Result<()> {
        Err(Error::new(
            ErrorCode::Invalid,
            "transaction logs require Prepare/Complete records",
        ))
    }
    fn admit(&self) -> Result<Box<dyn CommitPermit>> {
        let _enter = self.admission.read();
        let (binding, term) = self.authority()?;
        binding.permit(term, None)
    }
    fn admit_until(&self, deadline: Instant) -> Result<Box<dyn CommitPermit>> {
        let _enter = self
            .admission
            .try_read_until(deadline)
            .ok_or_else(read_timeout)?;
        let (binding, term) = self.authority_until(Some(deadline))?;
        binding.permit(term, Some(deadline))
    }
    fn append(&self, _bytes: &[u8], _commit_time: CommitTime) -> Result<()> {
        Err(Error::new(
            ErrorCode::Invalid,
            "transaction logs require Prepare/Complete records",
        ))
    }
}

fn read_timeout() -> Error {
    Error::new(ErrorCode::Transport, "read admission timed out")
}

impl Binding {
    fn gate_until(&self, deadline: Option<Instant>) -> Result<parking_lot::MutexGuard<'_, Gate>> {
        match deadline {
            Some(end) => self.state.gate.try_lock_until(end).ok_or_else(read_timeout),
            None => Ok(self.state.gate.lock()),
        }
    }

    fn admission_gate(
        &self,
        term: u64,
        deadline: Option<Instant>,
    ) -> Result<parking_lot::MutexGuard<'_, Gate>> {
        let mut gate = self.gate_until(deadline)?;
        self.leads(&gate, term)?;
        history::check_pending(&mut gate, term)?;
        Ok(gate)
    }

    fn permit(&self, term: u64, deadline: Option<Instant>) -> Result<Box<dyn CommitPermit>> {
        let mut gate = self.admission_gate(term, deadline)?;
        if self.state.recovering(term) {
            return Err(Error::new(ErrorCode::Busy, "internal write resolving"));
        }
        gate.active = gate
            .active
            .checked_add(1)
            .ok_or_else(|| storage("replica admission count exhausted"))?;
        Ok(Box::new(Permit {
            state: self.state.clone(),
            host: self.host.clone(),
            term,
            internal: None,
            historical: false,
            writer: self
                .state
                .writer_epochs
                .as_ref()
                .map(|epochs| epochs.enter()),
        }))
    }

    fn route(&self, command: Vec<u8>) -> Vec<u8> {
        match self.scope {
            Scope::Single(_) => command,
            #[cfg(feature = "rocksdb-engine")]
            Scope::Database(id) => group::envelope(id, &command),
        }
    }

    fn leads(&self, gate: &Gate, term: u64) -> Result<()> {
        self.state.ensure(gate)?;
        if self.host.leader_term() != Some(term) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "transaction log authority changed",
            ));
        }
        Ok(())
    }
}

impl<C: Into<Mode>> Log<C> {
    /// The current term, after a read barrier in it. This is enough for work
    /// that leaves everything to its proposal under the same term. Work which
    /// also holds locks or rows in memory needs the permit of `admit`.
    fn authority(&self) -> Result<(&Binding, u64)> {
        self.authority_until(None)
    }

    fn authority_until(&self, deadline: Option<Instant>) -> Result<(&Binding, u64)> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| Error::new(ErrorCode::Closed, "transaction log not started"))?;
        binding.state.ensure(&*binding.gate_until(deadline)?)?;
        let status = binding.host.status();
        if !status.is_leader {
            return Err(Error::new(ErrorCode::RouteChanged, "replica is not leader"));
        }
        let timeout = deadline.map_or(self.timeout, |end| {
            self.timeout
                .min(end.saturating_duration_since(Instant::now()))
        });
        if timeout.is_zero() {
            return Err(read_timeout());
        }
        binding
            .host
            .read_barrier(status.term, timeout)
            .map_err(|error| Error::new(ErrorCode::RouteChanged, error.to_string()))?;
        binding.leads(&*binding.gate_until(deadline)?, status.term)?;
        Ok((binding, status.term))
    }

    fn apply_record(&self, record: &Record, expected: Option<u64>) -> Result<Entry> {
        // The original internal permit is still active. A resolving worker
        // must be able to order a CAS Abort or finish a saved decision even
        // while new admissions (including another restore) are closed.
        if let Some(term) = expected {
            let _enter = self.admission.read();
            let (binding, authority) = self.authority()?;
            if authority != term {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    "internal authority changed",
                ));
            }
            let gate = binding.admission_gate(term, None)?;
            let internal = binding.state.internal.lock();
            if let Some(write) = internal.get(&record.transaction().id) {
                if record.transaction() != &write.transaction
                    || (write.resolving || write.term != term) && !write.can_resolve(record)
                {
                    return Err(Error::new(
                        ErrorCode::RouteChanged,
                        "internal write resolving",
                    ));
                }
                let resolving = write.resolving;
                drop(internal);
                if resolving {
                    // A new barrier may itself have applied the answer.
                    let saved = binding
                        .state
                        .transaction(record.transaction().id)?
                        .ok_or_else(|| storage("internal registration disappeared"))?;
                    if journal::acknowledge(record, &saved).is_ok() {
                        return Ok(saved);
                    }
                }
                drop(gate);
                drop(_enter);
                return self.apply_authorized(record, term);
            }
        }
        let permit = <Self as CommitLog>::admit(self)?;
        self.apply_admitted(record, &*permit, expected)
    }

    fn apply_admitted(
        &self,
        record: &Record,
        permit: &dyn CommitPermit,
        expected: Option<u64>,
    ) -> Result<Entry> {
        let authority = permit.authority().expect("persistent log permit");
        if expected.is_some_and(|term| term != authority) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "journal operation authority changed",
            ));
        }
        self.apply_authorized(record, authority)
    }

    fn apply_authorized(&self, record: &Record, authority: u64) -> Result<Entry> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?;
        let stamp = match &binding.state.running {
            Some(running) => running.stamp(record.transaction().id, sessions::now_ms()?),
            None => Stamp::default(),
        };
        let first_vote = {
            let index = binding.state.index.lock();
            let change =
                index
                    .sessions
                    .record(&index.transactions, record, stamp, index.position.index)?;
            let prior = change.prior(&index.transactions, record.transaction().id);
            journal::preflight(binding.state.owner, self.durable(), prior, record)?;
            let first_vote = prior.is_none_or(|entry| entry.participant.is_none());
            if let (Record::Prepare { rows, .. }, true) = (record, first_vote) {
                // The permit's barrier applied every earlier vote. One of them
                // may still wait for its locks after a restart or election.
                index.check_unowned(rows)?;
                if !sto_rocksdb::history::above_cutoff(
                    index.history.record.cutoff,
                    record.transaction().commit_time.timestamp(),
                ) {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "first vote is at or below the history cutoff",
                    ));
                }
            }
            first_vote
        };
        if let Record::Prepare { rows, .. } = record {
            for row in rows {
                binding.state.schema.key_for_log(row.table)?;
            }
            // Only the original voter has live locks, in either engine. Rows
            // that RocksDB still waits for are only known there. A saved Prepare
            // already matched its exact descriptor and payload in preflight.
            if first_vote {
                binding
                    .state
                    .engine
                    .check_prepare(record.transaction().id, rows)
                    .map_err(engine)?;
            }
        }
        self.propose(
            binding,
            authority,
            Operation::Record(Box::new(record.clone())),
            stamp,
        )?;
        let entry = binding
            .state
            .transaction(record.transaction().id)?
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::Unknown,
                    "applied journal record has no transaction",
                )
            })?;
        journal::acknowledge(record, &entry)?;
        Ok(entry)
    }

    fn propose(
        &self,
        binding: &Binding,
        authority: u64,
        operation: Operation,
        stamp: Stamp,
    ) -> Result<u64> {
        let expiry = operation.ends_session();
        let local_transaction = sto_core::protocol::verified::recovery::local_transaction(
            binding.state.running.is_some(),
            match &operation {
                Operation::Record(record) => record.transaction().members.len(),
                Operation::Session(_) => 0,
            },
        );
        let transaction = match &operation {
            Operation::Record(record) => Some(record.transaction().id),
            Operation::Session(_) => None,
        };
        let vote = match &operation {
            Operation::Record(record) if matches!(**record, Record::Prepare { .. }) => {
                let tx = record.transaction();
                Some((tx.id, tx.commit_time.timestamp()))
            }
            _ => None,
        };
        // Controls hold no transaction permit. Keep the direct-to-Raft
        // handoff out until this proposal is in the gate or has failed.
        let submitting = matches!(operation, Operation::Session(_)).then(|| self.admission.read());
        let rejected = || {
            if let (Some(id), Some(running)) = (expiry, &binding.state.running) {
                running.end_expiry(id, authority);
            }
        };
        let sequence = self
            .next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map_err(|_| storage("transaction log identity exhausted"))?;
        let command = wire::encode(&JournalCommand {
            version: COMMAND_VERSION,
            incarnation: self.incarnation,
            sequence,
            operation,
            stamp,
        })?;
        #[cfg(feature = "rocksdb-engine")]
        if matches!(binding.scope, Scope::Database(_))
            && command.len() > raft_host::MAX_COMMAND_BYTES - group::HEADER
        {
            return Err(Error::new(
                ErrorCode::Capacity,
                "database command too large",
            ));
        }
        if binding.host.leader_term() != Some(authority) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "journal authority changed",
            ));
        }
        {
            let mut gate = binding.state.gate.lock();
            binding.state.ensure(&gate)?;
            if let Some((id, time)) = vote {
                // A snapshot can close this HLC after preflight, but never
                // between this check and publishing the pending vote.
                if !sto_rocksdb::history::above_cutoff(gate.closed, time)
                    && binding
                        .state
                        .index
                        .lock()
                        .transactions
                        .get(&id)
                        .is_none_or(|entry| entry.participant.is_none())
                {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "snapshot already closed this time",
                    ));
                }
            }
            if let Some(id) = transaction {
                if let Some(write) = binding.state.internal.lock().get_mut(&id) {
                    write.proposals.retain(|key| gate.pending.contains_key(key));
                    write.proposals.push((self.incarnation, sequence));
                }
            }
            gate.pending.insert(
                (self.incarnation, sequence),
                PendingCommand {
                    term: authority,
                    bytes: command.clone(),
                    vote: vote.map(|(_, time)| time),
                },
            );
        }
        let command = binding.route(command);
        #[cfg(feature = "test-hooks")]
        if self.isolate_next.swap(false, Ordering::AcqRel) {
            binding.host.raft().expect("replicated log").set_isolated(true);
        }
        let proposal = binding.host.propose(authority, command, local_transaction).map_err(|error| {
            if !matches!(error, raft_host::AdmissionError::Unknown) {
                rejected();
                binding
                    .state
                    .gate
                    .lock()
                    .pending
                    .remove(&(self.incarnation, sequence));
            }
            Error::new(ErrorCode::Unknown, format!("journal admission: {error:?}"))
        })?;
        drop(submitting);
        match proposal.wait(self.timeout) {
            ProposalStatus::Applied => Ok(proposal.position.index),
            outcome => {
                if matches!(outcome, ProposalStatus::Discarded | ProposalStatus::Unknown) {
                    let state = Arc::downgrade(&binding.state);
                    let key = (self.incarnation, sequence);
                    proposal.on_discard(move || {
                        if let Some(state) = state.upgrade() {
                            state.gate.lock().pending.remove(&key);
                            if let (Some(id), Some(running)) = (expiry, &state.running) {
                                running.end_expiry(id, authority);
                            }
                        }
                    });
                }
                Err(Error::new(
                    ErrorCode::Unknown,
                    format!("journal completion: {outcome:?}"),
                ))
            }
        }
    }
}

impl<C: Into<Mode>> Journal for Log<C> {
    fn durable(&self) -> bool {
        self.binding
            .get()
            .is_some_and(|binding| binding.state.durable_transactions)
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        self.apply_record(record, None)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        let _permit = <Self as CommitLog>::admit(self)?;
        self.binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?
            .state
            .transaction(id)
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        let _permit = <Self as CommitLog>::admit(self)?;
        self.binding
            .get()
            .ok_or_else(|| storage("transaction log not started"))?
            .state
            .transactions()
    }
}

#[cfg(all(test, feature = "rocksdb-engine"))]
mod handoff_tests {
    use super::*;
    use crate::{
        node::{Handle, RunningNode},
        replication::ReplicaChange,
    };
    use std::thread;

    fn singleton(root: &Path, window: Option<wire::HistoryWindow>) -> RunningNode {
        open_singleton(root, window, true)
    }

    fn open_singleton(root: &Path, window: Option<wire::HistoryWindow>, create: bool) -> RunningNode {
        // An existing "rows" under the journal root denotes a legacy layout.
        RunningNode::start(serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":root.join("data"),"history":{"window":window}},
            "persistence":{"directory":root,"create":create},
            "owner":0,"nodes":1,"listen":mako_test_ports::address(),
            "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
        })).unwrap()).unwrap()
    }

    // Start the check while admission is closed. The local call waits for
    // the cutoff, but a status read or a wire challenge can run immediately.
    fn check_across_pause(handle: &Handle, during: impl FnOnce()) -> u64 {
        thread::scope(|scope| {
            let pause = handle.store.coordinators.write();
            let (send, receive) = mpsc::channel();
            let deadline = Instant::now() + Duration::from_secs(1);
            let checking = scope.spawn(move || {
                send.send(handle.check_authority(Duration::from_secs(1)))
                    .unwrap();
            });
            while !handle.store.journal_owner.is_locked() {
                assert!(Instant::now() < deadline && !checking.is_finished());
                thread::sleep(Duration::from_millis(1));
            }
            during();
            assert!(!checking.is_finished());
            drop(pause);
            receive.recv_timeout(Duration::from_secs(2)).unwrap().unwrap()
        })
    }

    fn check_status(handle: &Handle, term: u64, leader: bool) {
        let local = handle.raft_status().unwrap();
        let wire = handle.store.replica_status();
        assert!(local.healthy() && wire.healthy, "{local:?} {wire:?}");
        assert_eq!((local.term, local.is_leader), (term, leader));
        assert_eq!((wire.term, wire.leader), (term, leader));
        assert_eq!(local.leader, wire.leader_id);
    }

    #[test]
    fn a_history_pause_is_not_an_authority_handoff() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), None);
        let handle = Handle::from(&node);
        let term = handle.check_authority(Duration::from_secs(1)).unwrap();
        let observed = check_across_pause(&handle, || check_status(&handle, term, true));
        assert_eq!(observed, term);
    }

    #[test]
    fn published_status_includes_both_fences_without_waiting_for_apply() {
        for log_fault in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let node = singleton(root.path(), None);
            let handle = Handle::from(&node);
            assert!(handle.raft_status().unwrap().healthy());
            let log = node.store.local.get().unwrap();
            let state = &log.binding.get().unwrap().state;
            let mut gate = state.gate.lock();
            if log_fault {
                state.fail(&mut gate, &storage("apply failed"));
            } else {
                node.store.fence(storage("shard failed"));
            }
            let (status, wire) = thread::scope(|scope| {
                let (send, receive) = mpsc::channel();
                scope.spawn(move || {
                    send.send((handle.raft_status().unwrap(), handle.store.replica_status()))
                        .unwrap();
                });
                let observed = receive.recv_timeout(Duration::from_secs(1));
                drop(gate);
                observed.expect("status waited for the application gate")
            });
            assert!(!wire.healthy);
            assert!(
                !status.healthy(),
                "missing published fence, log fault {log_fault}"
            );
            assert_eq!(status.failure, wire.stalled);
            assert!(status.failure.is_some());
        }
    }

    fn learner() -> ReplicaChange {
        let [raft, endpoint] = [(); 2].map(|_| mako_test_ports::listener());
        ReplicaChange::AddLearner {
            id: 2,
            raft: raft.local_addr().unwrap().to_string(),
            endpoint: endpoint.local_addr().unwrap().to_string(),
        }
    }

    fn wait_for_pause(store: &Store) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !store.coordinators.is_locked_exclusive() {
            assert!(Instant::now() < deadline, "coordinator admission never paused");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn authority_waits_for_the_history_proposal_within_its_deadline() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), Some(wire::HistoryWindow::KeepAll));
        let handle = Handle::from(&node);
        let store = &node.store;
        let log = store.local.get().unwrap();
        let mut worker = store.database.worker().unwrap();
        let mut client = crate::client::Client::new(
            node.network.clone(), Default::default(), wire::Stream { node: 0, worker: 1 },
            0, Duration::from_secs(5),
        ).unwrap();
        client.run(store.clone(), &mut worker, |tx| {
            tx.mutate_routed(
                &node.schema, wire::TableKey { table: 1, warehouse: 0 },
                wire::Mutation::Put, b"key", b"value",
            )
        }).unwrap();
        let before = log.status().unwrap();
        thread::scope(|scope| {
            // The real collector has to take admission exclusively inside
            // propose_history, after pausing coordinators. No add is running.
            let proposal = log.admission.read();
            store.history.configure(crate::history::Scope::Single, wire::HistoryOptions {
                window: Some(wire::HistoryWindow::Seconds(0)),
                ..Default::default()
            });
            wait_for_pause(store);
            let (send, receive) = mpsc::channel();
            let check = &handle;
            let long = scope.spawn(move || check.check_authority(Duration::from_secs(10)));
            let short = Duration::from_millis(100);
            scope.spawn(move || {
                check_status(check, before.term, true);
                let start = Instant::now();
                send.send((check.check_authority(short), start.elapsed())).unwrap();
            });
            let timed = receive.recv_timeout(Duration::from_secs(2));
            let early = long.is_finished();
            drop(proposal);
            let (reply, elapsed) = timed.expect("authority ignored its deadline");
            let error = reply.unwrap_err();
            assert_eq!(error.code, ErrorCode::Busy, "{error}");
            assert!(error.message.contains("history"), "{error}");
            assert!(elapsed >= short, "{elapsed:?}");
            assert!(!early, "authority did not wait for the cutoff");
            assert_eq!(long.join().unwrap().unwrap(), before.term);
        });
        assert!(!log.history(None).unwrap().cutoff.is_zero());
        assert_eq!(log.status().unwrap().membership, before.membership);
        store.protect_coordinator().unwrap();
    }

    #[test]
    fn authority_reports_handoff_while_the_first_add_drains_a_transaction() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), Some(wire::HistoryWindow::KeepAll));
        let handle = Handle::from(&node);
        let before = handle.raft_status().unwrap();
        let wait = Duration::from_secs(10);
        thread::scope(|scope| {
            let held = node.store.protect_coordinator().unwrap();
            let add = scope.spawn(|| handle.change_embedded_membership(
                before.term, before.membership.index, learner(), wait,
            ));
            wait_for_pause(&node.store);
            let (send, receive) = mpsc::channel();
            let check = &handle;
            scope.spawn(move || {
                check_status(check, before.term, true);
                send.send(check.check_authority(wait)).unwrap();
            });
            let reply = receive.recv_timeout(Duration::from_secs(2));
            drop(held);
            let error = reply.expect("authority waited for the add").unwrap_err();
            assert_eq!(error.code, ErrorCode::Busy);
            assert_eq!(error.message, "Raft handoff in progress");
            add.join().unwrap().unwrap();
        });
        assert!(handle.check_authority(wait).unwrap() > before.term);
    }

    fn shutdown_during_maintenance(
        root: &Path,
        mut node: RunningNode,
        schedule: impl FnOnce(&Store),
    ) -> RunningNode {
        let wait = Duration::from_secs(10);
        let handle = Handle::from(&node);
        let before = handle.raft_status().unwrap();
        handle
            .change_embedded_membership(before.term, before.membership.index, learner(), wait)
            .unwrap();

        // One voter can commit. Hold apply so the timer cannot finish its
        // proposal until shutdown releases the wait or the log times out.
        let host = node.store.raft.get().unwrap();
        let paused = host.pause_application(wait).unwrap();
        schedule(&node.store);
        let deadline = Instant::now() + wait;
        while host.status().committed.index == paused.position.index {
            assert!(
                Instant::now() < deadline,
                "maintenance proposal did not commit"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let committed = host.status().committed;
        assert_eq!(host.status().applied, paused.position);
        let start = Instant::now();
        node.shutdown();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "shutdown took {elapsed:?}"
        );
        drop((paused, handle, node));

        // The interrupted waiter leaves the committed command for replay.
        let reopened = open_singleton(root, Some(wire::HistoryWindow::KeepAll), false);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !reopened.ready() {
            assert!(
                Instant::now() < deadline,
                "reopened voter did not become ready"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(reopened.store.raft_status().unwrap().applied.index >= committed.index);
        reopened
    }

    #[test]
    fn shutdown_interrupts_a_history_proposal_waiting_for_apply() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), Some(wire::HistoryWindow::KeepAll));
        let connect = |node: &RunningNode| {
            crate::gateway_client::GatewayClient::connect(
                node.address().into(),
                Duration::from_secs(5),
            )
            .unwrap()
        };
        let mut client = connect(&node);
        let route = client
            .resolve(wire::RouteRequest {
                table: Some(1),
                name: None,
                warehouse: 0,
                key: b"k".to_vec(),
            })
            .unwrap();
        client.put(route.clone(), b"k", b"value").unwrap();
        drop(client);
        let reopened = shutdown_during_maintenance(root.path(), node, |store| {
            store.history.configure(
                crate::history::Scope::Single,
                wire::HistoryOptions {
                    window: Some(wire::HistoryWindow::Seconds(0)),
                    ..Default::default()
                },
            );
            wait_for_pause(store);
        });
        assert!(!reopened.store.log.history(None).unwrap().cutoff.is_zero());
        assert_eq!(
            connect(&reopened).get(route, b"k").unwrap().unwrap(),
            b"value"
        );
    }

    #[test]
    fn shutdown_interrupts_an_expiry_proposal_waiting_for_apply() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), Some(wire::HistoryWindow::KeepAll));
        let log = node.store.local.get().unwrap();
        // Start the timer only after apply is paused so expiry cannot race setup.
        log.binding.get().unwrap().expiry.lock().take();
        log.open(sessions::Kind::Client).unwrap();
        log.configure(sessions::Limits {
            idle_ms: 1,
            ..Default::default()
        })
        .unwrap();
        let reopened = shutdown_during_maintenance(root.path(), node, |store| {
            store.local.get().unwrap().start_expiry(store).unwrap();
        });
        let log = reopened.store.local.get().unwrap();
        let state = &log.binding.get().unwrap().state;
        assert!(state.index.lock().sessions.live.is_empty());
    }

    #[test]
    fn slow_raft_authority_does_not_hold_coordinator_admission() {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), Some(wire::HistoryWindow::KeepAll));
        let handle = Handle::from(&node);
        let before = handle.raft_status().unwrap();
        let wait = Duration::from_secs(10);
        handle.change_embedded_membership(
            before.term, before.membership.index, learner(), wait,
        ).unwrap();
        let host = node.store.raft.get().unwrap();
        let term = host.status().term;
        // A committed but unapplied entry must hold the read barrier.
        let paused = host.pause_application(wait).unwrap();
        let pending = host.change_membership(term, raft_host::MembershipChange::Remove(2)).unwrap();
        let deadline = Instant::now() + wait;
        while !pending.is_committed() {
            assert!(Instant::now() < deadline, "removal did not commit");
            thread::sleep(Duration::from_millis(1));
        }
        thread::scope(|scope| {
            let check = scope.spawn(|| handle.check_authority(wait));
            while !node.store.journal_owner.is_locked() {
                assert!(Instant::now() < deadline && !check.is_finished());
                thread::sleep(Duration::from_millis(1));
            }
            // The collector can still take its exclusive guard, then a new
            // coordinator can enter, all before the read barrier returns.
            drop(node.store.coordinators.try_write_for(Duration::from_secs(1))
                .expect("authority blocked the collector"));
            assert_eq!(handle.coordinator_term(), Some(term));
            assert_eq!(host.status().applied, paused.position);
            assert!(!check.is_finished());
            drop(paused);
            assert_eq!(check.join().unwrap().unwrap(), term);
        });
        assert_eq!(pending.wait(wait), ProposalStatus::Applied);
    }

    // Block a real checkpoint before the transfer, or the first replay after
    // the journal has changed hands. Neither operation can finish until we
    // release the application index. No disk timing or test hooks required.
    fn held_index(checkpoint: bool) {
        let root = tempfile::tempdir().unwrap();
        let node = singleton(root.path(), None);
        let handle = Handle::from(&node);
        let log = node.store.local.get().unwrap();
        let state = &log.binding.get().unwrap().state;
        let status = log.status().unwrap();
        let change = learner();
        let error = thread::scope(|scope| {
            let held = state.index.lock();
            let cut = checkpoint.then(|| scope.spawn(|| log.checkpoint().unwrap()));
            if checkpoint {
                let start = Instant::now();
                while state.gate.try_lock_for(Duration::from_millis(20)).is_some() {
                    assert!(
                        start.elapsed() < Duration::from_secs(10),
                        "checkpoint never started"
                    );
                    thread::yield_now();
                }
            }
            let (done, result) = mpsc::channel();
            let h = &handle;
            let retry = change.clone();
            let task = scope.spawn(move || {
                let reply = h.change_embedded_membership(
                    status.term,
                    status.membership.index,
                    change,
                    Duration::from_millis(250),
                );
                done.send(reply).unwrap();
            });
            let reply = result.recv_timeout(Duration::from_secs(2));
            let serving = log.status().unwrap().is_leader;
            let reservation = (!checkpoint).then(|| {
                check_status(h, status.term, false);
                assert!(matches!(
                    crate::replication::confirm_leader(
                        &node.store, node.store.owner, status.group, status.term, 500,
                    ),
                    wire::Reply::Error(error) if error.code == ErrorCode::RouteChanged
                ));
                assert_eq!(
                    h.check_authority(Duration::from_millis(10))
                        .unwrap_err()
                        .code,
                    ErrorCode::Busy
                );
                let refused = h
                    .change_embedded_membership(
                        status.term,
                        status.membership.index,
                        retry,
                        Duration::from_millis(250),
                    )
                    .unwrap_err();
                assert_eq!(refused.code, ErrorCode::Busy);
                assert!(refused.message.contains("not submitted"));
                let (started, waiting) = mpsc::channel();
                let reserve = scope.spawn(move || {
                    started.send(()).unwrap();
                    h.coordinator_term()
                });
                waiting.recv().unwrap();
                reserve
            });
            drop(held);
            if let Some(cut) = cut {
                assert_eq!(cut.join().unwrap(), status.applied);
            }
            task.join().unwrap();
            assert_eq!(serving, checkpoint, "direct authority must end at take");
            if let Some(reservation) = reservation {
                let term = reservation.join().unwrap().expect("wait for the new owner");
                assert!(term > status.term);
            }
            reply
                .expect("first add blocked on the application index past its deadline")
                .unwrap_err()
        });
        if checkpoint {
            assert_eq!(error.code, ErrorCode::Busy, "{error}");
            assert!(error.message.contains("not submitted"), "{error}");
            assert_eq!(log.status().unwrap().membership, status.membership);
            assert_eq!(
                handle.check_authority(Duration::from_secs(5)).unwrap(),
                status.term
            );
        } else {
            assert_eq!(error.code, ErrorCode::Unknown, "{error}");
            assert!(error.message.contains("membership"), "{error}");
            let start = Instant::now();
            while handle.check_authority(Duration::from_millis(250)).is_err() {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "{:?}",
                    log.status()
                );
                thread::sleep(Duration::from_millis(10));
            }
            let after = log.status().unwrap();
            assert!(after.term > status.term);
            assert_eq!(after.membership.learners[0].id, 2);
            assert_eq!(after.membership.index, status.committed.index + 1);

            // With Raft attached, a wire challenge can prove leadership
            // during the pause. A transfer excludes both checks.
            let confirm = || {
                crate::replication::confirm_leader(
                    &node.store,
                    node.store.owner,
                    after.group,
                    after.term,
                    500,
                )
            };
            let observed = check_across_pause(&handle, || {
                check_status(&handle, after.term, true);
                assert!(matches!(confirm(), wire::Reply::LeaderConfirmed(_)));
            });
            assert_eq!(observed, after.term);
            let _transfer = node.store.journal_owner.write();
            assert!(matches!(
                confirm(),
                wire::Reply::Error(error) if error.code == ErrorCode::RouteChanged
            ));
        }
    }

    #[test]
    fn checkpoint_holding_the_log_expires_first_add_without_submitting() {
        held_index(true);
    }

    #[test]
    fn first_add_can_time_out_during_replay_and_finish_once() {
        held_index(false);
    }
}
