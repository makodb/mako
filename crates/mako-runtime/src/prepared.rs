//! Affine native participants owned by the shard service through a saved decision.
use crate::{
    rpc::Network,
    storage::{engine, Protection, Store},
    wire::*,
};
use mako_storage_api as sto;
use std::{
    sync::{atomic::Ordering, Arc, Weak},
    time::{Duration, Instant},
};
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::verified::two_phase::{self as core, Phase};
use sto_core::protocol::{
    contracts::ParticipantEngine,
    journal::{Outcome, Record, Transaction, TransactionId},
    participant::Lane,
    sessions::{self, ParticipantPin},
};

pub(crate) struct NativeEngine {
    worker: sto::Worker,
    store: Weak<Store>,
    network: Arc<Network>,
    protection: Option<Protection>,
    participant_pin: Option<ParticipantPin>,
    retained: bool,
    phase: Phase,
    id: Option<TransactionId>,
    lease: Option<u64>,
    term: Option<u32>,
    transaction: Option<Transaction>,
    proposal: Option<MakoTimestamp>,
    prepared_rows: Option<Vec<sto_core::protocol::redo::Row>>,
    receipt: Option<GatewayReceipt>,
    last_progress: Instant,
    staged_bytes: usize,
    snapshot_only: bool,
    wrote: bool,
}
impl NativeEngine {
    pub(crate) fn new(store: &Arc<Store>, network: Arc<Network>) -> Result<Self> {
        Ok(Self {
            worker: store.database.worker().map_err(engine)?,
            store: Arc::downgrade(store),
            network,
            protection: None,
            participant_pin: None,
            retained: false,
            phase: Phase::Executing,
            id: None,
            lease: None,
            term: None,
            transaction: None,
            proposal: None,
            prepared_rows: None,
            receipt: None,
            last_progress: Instant::now(),
            staged_bytes: 0,
            snapshot_only: false,
            wrote: false,
        })
    }
    fn store(&self) -> Result<Arc<Store>> {
        self.store
            .upgrade()
            .ok_or_else(|| Error::new(ErrorCode::Closed, "shard stopped"))
    }
    fn abort_unprepared(&mut self) -> Result<()> {
        if !core::may_abort_locally(self.phase) {
            return Err(Error::new(
                ErrorCode::Unknown,
                "prepared participant needs a saved decision",
            ));
        }
        self.worker.abort().map_err(engine)?;
        self.retained = false;
        self.phase = Phase::Aborted;
        self.protection.take();
        self.participant_pin.take();
        Ok(())
    }

    fn pin_participant(&mut self, store: &Store, id: TransactionId) -> Result<()> {
        if self.participant_pin.is_none() && sessions::numbered(id.incarnation) {
            if let Some(sessions) = store.log.sessions() {
                self.participant_pin = Some(sessions.retain_participant(id)?);
            }
        }
        Ok(())
    }

    fn lock(&mut self, id: TransactionId, lease: u64, term: u32) -> Result<TransactionValue> {
        if !sto_core::protocol::verified::admission::historical_prepare(self.snapshot_only) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot participant cannot prepare",
            ));
        }
        let store = self.store()?;
        if self.id == Some(id) {
            if let Some(timestamp) = self.proposal {
                return Ok(TransactionValue::Locked {
                    timestamp,
                    durable: store.journal.durable(),
                });
            }
        }
        if !self.retained || !matches!(self.phase, Phase::Executing) {
            return Err(Error::new(
                ErrorCode::Conflict,
                "participant is not executing",
            ));
        }
        if term < store.term.load(Ordering::Acquire) {
            return Err(Error::new(
                ErrorCode::Conflict,
                "application term changed before locking",
            ));
        }
        self.protection.as_ref().expect("executing epoch").check()?;
        self.pin_participant(&store, id)?;
        let mut participant = self.worker.resume_participant().map_err(engine)?;
        let result = participant
            .lock()
            .and_then(|()| participant.timestamp())
            .map_err(engine);
        participant.retain();
        let timestamp = result?;
        self.id = Some(id);
        self.lease = Some(lease);
        self.term = Some(term);
        self.proposal = Some(timestamp);
        self.phase = Phase::Locked;
        self.last_progress = Instant::now();
        Ok(TransactionValue::Locked {
            timestamp,
            durable: store.journal.durable(),
        })
    }

    fn validate_read(&mut self, transaction: &Transaction) -> Result<TransactionValue> {
        if self.id != Some(transaction.id)
            || !self.retained
            || self
                .proposal
                .is_none_or(|time| transaction.commit_time.timestamp() < time)
            || !core::may_validate_read(self.phase, self.snapshot_only, self.wrote)
        {
            return Err(Error::new(
                ErrorCode::Conflict,
                "no locked read participant",
            ));
        }
        let store = self.store()?;
        if transaction.durable != store.journal.durable() {
            return Err(Error::new(ErrorCode::Invalid, "read durability mismatch"));
        }
        let protection = self.protection.as_ref().expect("locked epoch");
        protection.check()?;
        let mut participant = self.worker.resume_participant().map_err(engine)?;
        // Bind the same logical time and validate the same point and predicate
        // dependencies as Prepare. There is no vote or recoverable intent.
        let rows = participant
            .validate()
            .and_then(|()| participant.prepared_rows(transaction.commit_time));
        participant.retain();
        if !rows.map_err(engine)?.is_empty() {
            return Err(Error::new(ErrorCode::Invalid, "read produced staged rows"));
        }
        // A local term check alone cannot exclude an isolated old leader.
        // Obtain a fresh read barrier while still holding the original locks.
        let current = store.log.admit()?;
        if current.authority() != protection.authority() {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read authority changed",
            ));
        }
        current.check_read_time(transaction.commit_time.timestamp())?;
        protection.check()?;
        self.last_progress = Instant::now();
        Ok(TransactionValue::ReadValidated)
    }

    fn prepare(
        &mut self,
        transaction: &Transaction,
        receipt: Option<&GatewayReceipt>,
    ) -> Result<TransactionValue> {
        if !sto_core::protocol::verified::admission::historical_prepare(self.snapshot_only) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot participant cannot prepare",
            ));
        }
        let store = self.store()?;
        if self.id != Some(transaction.id) || !self.retained {
            return Err(Error::new(
                ErrorCode::Conflict,
                "prepare has no locked participant",
            ));
        }
        if self
            .transaction
            .as_ref()
            .is_some_and(|prior| prior != transaction)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "prepared descriptor changed",
            ));
        }
        if self.transaction.is_some() && self.receipt.as_ref() != receipt {
            return Err(Error::new(
                ErrorCode::Invalid,
                "prepared gateway receipt changed",
            ));
        }
        if matches!(self.phase, Phase::Prepared) {
            return Ok(TransactionValue::Prepared);
        }
        if !matches!(self.phase, Phase::Locked | Phase::Preparing) {
            return Err(Error::new(
                ErrorCode::Conflict,
                "participant cannot prepare",
            ));
        }
        self.protection.as_ref().expect("locked epoch").check()?;
        if self.prepared_rows.is_none() {
            let mut participant = self.worker.resume_participant().map_err(engine)?;
            let result = (|| {
                participant.validate().map_err(engine)?;
                participant
                    .prepared_rows_for(transaction.id, transaction.commit_time)
                    .map_err(engine)
            })();
            // Retain even if append or validation later refuses. Only a saved
            // Abort may release a participant after its prepare might be saved.
            participant.retain();
            self.prepared_rows = Some(result?);
            self.phase = core::begin_prepare(self.phase, true, true);
            self.transaction = Some(transaction.clone());
            self.receipt = receipt.cloned();
        }
        store.journal.apply(&Record::Prepare {
            transaction: transaction.clone(),
            rows: self.prepared_rows.as_ref().expect("frozen redo").clone(),
            receipt: self.receipt.clone(),
        })?;
        self.phase = core::prepared(self.phase, true);
        self.last_progress = Instant::now();
        Ok(TransactionValue::Prepared)
    }
    fn complete(
        &mut self,
        transaction: &Transaction,
        outcome: Outcome,
    ) -> Result<TransactionValue> {
        let store = self.store()?;
        if self
            .transaction
            .as_ref()
            .is_some_and(|prior| prior.id == transaction.id && prior != transaction)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "completion descriptor changed",
            ));
        }
        // Verify authority rather than treating a delayed client message as a
        // decision. An unreachable authority leaves protection in place.
        if decision(&store, &self.network, transaction, false)? != Some(outcome) {
            return Err(Error::new(
                ErrorCode::Unknown,
                "completion has no matching saved decision",
            ));
        }
        let current = self.id == Some(transaction.id);
        let saved = store.journal.lookup(transaction.id)?;
        if saved
            .as_ref()
            .is_some_and(|entry| entry.transaction != *transaction)
        {
            return Err(Error::new(ErrorCode::Invalid, "transaction ID reused"));
        }
        let completed = saved
            .as_ref()
            .and_then(|e| e.participant.as_ref())
            .and_then(|p| p.outcome);
        if let Some(saved) = completed {
            if saved != outcome {
                return Err(Error::new(
                    ErrorCode::Conflict,
                    "participant outcome changed",
                ));
            }
            if !current || !self.retained {
                return Ok(TransactionValue::Completed(outcome));
            }
        }
        if outcome == Outcome::Commit
            && (!current
                || !self.retained
                || !matches!(self.phase, Phase::Preparing | Phase::Prepared))
        {
            return Err(Error::new(
                ErrorCode::Unknown,
                "prepared intent needs recovery before commit",
            ));
        }
        // Persistent adapters atomically save completion with committed rows.
        // Volatile receipts remain private to this serial worker until install.
        if completed.is_none() {
            store.journal.apply(&Record::Complete {
                transaction: transaction.clone(),
                outcome,
            })?;
        }
        if current && self.retained {
            let result = store.log.publish(transaction.id, &mut || {
                if outcome == Outcome::Commit {
                    let mut participant = self.worker.resume_participant().map_err(engine)?;
                    match participant
                        .install(transaction.commit_time.timestamp())
                        .map_err(engine)
                    {
                        Ok(()) => participant.finish(true).map(|_| ()).map_err(engine),
                        Err(error) => {
                            participant.retain();
                            Err(error)
                        }
                    }
                } else {
                    self.worker.abort().map_err(engine)
                }
            });
            if let Err(error) = result {
                // A saved completion must never expose a partly installed RAM
                // image to another transaction. Restart rebuilds durable rows.
                store.fence(error.clone());
                return Err(Error::new(ErrorCode::Unknown, error.to_string()));
            }
            self.retained = false;
            self.prepared_rows = None;
            // Retry evidence now belongs to the journal. An idle lane must
            // not keep a second copy after acknowledgement or expiry.
            self.receipt = None;
            // A Preparing state can resolve a saved Prepare whose reply was lost.
            self.phase = core::prepared(self.phase, true);
            self.phase = core::finish(self.phase, outcome.decision(), true, true);
            self.protection.take();
            self.participant_pin.take();
        }
        self.last_progress = Instant::now();
        Ok(TransactionValue::Completed(outcome))
    }
    /// Hold a saved, unfinished transaction again. Returns false if there is
    /// nothing to hold. The caller listed the unfinished entries before this
    /// request reached the worker, which may have finished this one meanwhile.
    /// Only this thread finishes its stream, so read the saved state again here.
    pub(crate) fn restore(&mut self, id: TransactionId) -> Result<bool> {
        let store = self.store()?;
        let entry = store.journal.lookup(id)?.ok_or_else(|| {
            Error::new(
                ErrorCode::Unknown,
                "unfinished transaction left the journal",
            )
        })?;
        if !entry.unresolved() {
            return Ok(false);
        }
        let transaction = entry.transaction;
        store
            .term
            .fetch_max(transaction.commit_time.term().get(), Ordering::AcqRel);
        if self.retained {
            if self.transaction.as_ref() == Some(&transaction) {
                // Reacquire authority for a new term without dropping locks.
                self.protection = Some(store.protect_recovered()?);
                return Ok(true);
            }
            self.abort_unprepared()?;
        }
        self.protection = Some(store.protect_recovered()?);
        self.pin_participant(&store, id)?;
        let prepared = entry.participant.expect("unresolved participant");
        let rows = prepared.rows.expect("unresolved intent");
        let mut participant = self
            .worker
            .begin_participant(transaction.commit_time.term().get())
            .map_err(engine)?;
        let result = (|| {
            for row in &rows {
                let table = store.table_for_log(row.table)?;
                let mutation = if row.value.is_some() {
                    sto::Mutation::Put
                } else {
                    sto::Mutation::Remove
                };
                if !participant
                    .mutate(
                        &table.tree,
                        row.table,
                        mutation,
                        &row.key,
                        row.value.as_deref().unwrap_or_default(),
                        false,
                    )
                    .map_err(engine)?
                {
                    // An insert followed by delete may have prepared a final
                    // tombstone for an originally absent key. Rebuild a private
                    // tombstone intent so another insertion cannot pass it.
                    if row.value.is_some()
                        || !participant
                            .mutate(
                                &table.tree,
                                row.table,
                                sto::Mutation::Put,
                                &row.key,
                                &[],
                                false,
                            )
                            .map_err(engine)?
                        || !participant
                            .mutate(
                                &table.tree,
                                row.table,
                                sto::Mutation::Remove,
                                &row.key,
                                &[],
                                false,
                            )
                            .map_err(engine)?
                    {
                        return Err(Error::new(
                            ErrorCode::Unknown,
                            "prepared intent cannot be restored",
                        ));
                    }
                }
            }
            participant.lock().map_err(engine)?;
            participant.validate().map_err(engine)?;
            let restored = participant
                .prepared_rows_for(transaction.id, transaction.commit_time)
                .map_err(engine)?;
            if restored != rows {
                return Err(Error::new(
                    ErrorCode::Unknown,
                    "recovered intent differs from saved prepare",
                ));
            }
            Ok(())
        })();
        participant.retain();
        self.retained = true;
        self.phase = Phase::Prepared;
        self.id = Some(transaction.id);
        self.lease = transaction.member(store.owner).map(|member| member.lease);
        self.term = Some(transaction.commit_time.term().get());
        self.transaction = Some(transaction);
        self.prepared_rows = Some(rows);
        self.receipt = prepared.receipt;
        self.last_progress = Instant::now() - Duration::from_secs(31);
        if let Err(error) = &result {
            store.fence(error.clone());
        }
        result.map(|()| true)
    }
}
impl ParticipantEngine for NativeEngine {
    fn minimum_term(&self) -> u32 {
        self.store
            .upgrade()
            .map_or(u32::MAX, |store| store.term.load(Ordering::Acquire))
    }
    fn accepts(&self, action: &Action) -> bool {
        match self.phase {
            Phase::Executing | Phase::Committed | Phase::Aborted => true,
            Phase::Locked => *action == Action::Abort,
            Phase::Preparing | Phase::Prepared => false,
        }
    }
    fn release_terminal(&mut self) {
        self.protection.take();
    }
    fn retain_uncertain(&mut self) {}
    fn execute(&mut self, request: &Request, begin: bool) -> Result<Value> {
        if begin
            && request.action != Action::Abort
            && self
                .store()?
                .membership
                .get()
                .is_some_and(|m| !m.origin(request.stream.node))
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "coordinator is not active in the registry",
            ));
        }
        let store = self.store()?;
        store.health()?;
        if begin {
            if self.retained {
                self.abort_unprepared()?;
            }
            self.protection.take();
            self.id = None;
            self.lease = None;
            self.term = None;
            self.transaction = None;
            self.proposal = None;
            self.prepared_rows = None;
            self.receipt = None;
            self.phase = Phase::Executing;
            self.staged_bytes = 0;
            self.snapshot_only = false;
            self.wrote = false;
            store
                .term
                .fetch_max(request.identity.term, Ordering::AcqRel);
            if request.action != Action::Abort {
                self.protection = Some(store.protect_participant(request.stream.node)?);
                // A fresh historical participant needs the authority
                // check, but never a RocksDB sequence snapshot.
                if request.action != Action::SnapshotBegin || !store.logged_history() {
                    self.worker
                        .begin_participant(request.identity.term)
                        .map_err(engine)?
                        .retain();
                    self.retained = true;
                }
            }
        }
        self.last_progress = Instant::now();
        if request.action == Action::Abort {
            self.abort_unprepared()?;
            return Ok(Value::Done);
        }
        let historical = matches!(
            request.action,
            Action::SnapshotBegin | Action::SnapshotGet { .. } | Action::SnapshotScanPage { .. }
        );
        if !sto_core::protocol::verified::admission::historical_operation(
            self.snapshot_only,
            historical,
            self.wrote,
            matches!(self.phase, Phase::Executing),
            matches!(
                request.action,
                Action::Stage { .. } | Action::Install { .. } | Action::Validate
            ),
        ) {
            self.abort_unprepared()?;
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot participant is read-only",
            ));
        }
        if historical && !self.snapshot_only {
            if store.logged_history() {
                // Historical reads go through the log. End the unused STO
                // transaction and its native sequence snapshot before the
                // lease becomes the only protection against compaction.
                if self.retained {
                    self.worker.abort().map_err(engine)?;
                    self.retained = false;
                }
                self.protection
                    .as_mut()
                    .expect("executing epoch")
                    .historical();
            }
            self.snapshot_only = true;
        }
        if let Action::Stage { writes } = &request.action {
            self.wrote = true;
            let limit = if store.journal.durable() {
                sto_core::limits::MAX_TRANSACTION_BYTES
            } else {
                sto_core::protocol::journal::MAX_VOLATILE_PREPARE_BYTES
            };
            let bytes = writes.iter().fold(self.staged_bytes, |n, w| {
                n.saturating_add(w.key.len()).saturating_add(w.value.len())
            });
            if bytes > limit {
                self.abort_unprepared()?;
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "cumulative staged values exceed transaction byte limit",
                ));
            }
            self.staged_bytes = bytes;
        }
        let result = {
            let mut participant = self
                .retained
                .then(|| self.worker.resume_participant().map_err(engine))
                .transpose()?;
            let result = execute(
                &store,
                self.protection.as_ref().expect("executing epoch"),
                participant.as_mut(),
                request.identity,
                &request.action,
            );
            if let Some(participant) = participant {
                participant.retain();
            }
            result
        };
        if result.is_err() {
            self.abort_unprepared()?;
        }
        result
    }
}
impl Drop for NativeEngine {
    fn drop(&mut self) {
        if matches!(self.phase, Phase::Preparing | Phase::Prepared) {
            if let Some(store) = self.store.upgrade() {
                // A worker panic can unwind this owner independently of shard
                // shutdown. Fence before native Drop releases its locks, and
                // keep migration blocked until the shard itself is retired.
                store.fence(Error::new(ErrorCode::Unknown, "prepared worker terminated"));
                if let Some(protection) = self.protection.take() {
                    store.quarantine(protection);
                }
            }
        }
        let _ = self.worker.abort();
        // Durable intent survives and must be restored before serving again.
    }
}

pub(crate) fn transaction(
    lane: &mut Lane<NativeEngine>,
    request: TransactionRequest,
) -> TransactionResponse {
    let owner = lane
        .engine()
        .store
        .upgrade()
        .map_or(u32::MAX, |store| store.owner);
    let current = lane.owns_transaction(&request)
        || (lane.engine().id == Some(request.id)
            && lane.engine().lease == Some(request.lease)
            && lane.engine().term == Some(request.term));
    let result = (|| {
        if request.lease == 0 {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid transaction request",
            ));
        }
        match &request.action {
            TransactionAction::Lock => {
                if !current {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "lock does not own this attempt",
                    ));
                }
                lane.engine_mut()
                    .lock(request.id, request.lease, request.term)
            }
            TransactionAction::ValidateRead(transaction)
            | TransactionAction::Prepare(transaction)
            | TransactionAction::PrepareGateway { transaction, .. }
            | TransactionAction::Decide { transaction, .. } => {
                transaction.validate()?;
                if transaction.id != request.id
                    || transaction.commit_time.term().get() != request.term
                    || transaction
                        .member(owner)
                        .is_none_or(|member| member.lease != request.lease)
                {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "transaction envelope mismatch",
                    ));
                }
                if matches!(request.action, TransactionAction::ValidateRead(_)) {
                    if !current {
                        return Err(Error::new(
                            ErrorCode::Conflict,
                            "read does not own this attempt",
                        ));
                    }
                    lane.engine_mut().validate_read(transaction)
                } else if matches!(
                    request.action,
                    TransactionAction::Prepare(_) | TransactionAction::PrepareGateway { .. }
                ) {
                    if !current {
                        return Err(Error::new(
                            ErrorCode::Conflict,
                            "prepare does not own this attempt",
                        ));
                    }
                    let receipt = match &request.action {
                        TransactionAction::PrepareGateway { receipt, .. } => Some(receipt),
                        _ => None,
                    };
                    lane.engine_mut().prepare(transaction, receipt)
                } else if let TransactionAction::Decide { outcome, .. } = request.action {
                    lane.engine_mut().complete(transaction, outcome)
                } else {
                    unreachable!()
                }
            }
        }
    })();
    if current {
        match lane.engine().phase {
            Phase::Preparing | Phase::Prepared => lane.seal_external(),
            Phase::Committed => lane.finish_external(Outcome::Commit),
            Phase::Aborted => lane.finish_external(Outcome::Abort),
            _ => (),
        }
    }
    TransactionResponse {
        id: request.id,
        owner,
        result,
    }
}

pub(crate) fn resolve_idle(lane: &mut Lane<NativeEngine>) {
    let engine = lane.engine_mut();
    if engine.last_progress.elapsed() < Duration::from_secs(30) {
        return;
    }
    if (engine.retained || engine.snapshot_only)
        && matches!(engine.phase, Phase::Executing | Phase::Locked)
    {
        if engine.abort_unprepared().is_ok() {
            lane.finish_external(Outcome::Abort);
        }
        return;
    }
    if !matches!(engine.phase, Phase::Preparing | Phase::Prepared) {
        return;
    }
    resolve_prepared(lane);
}

/// Only the restored vote can retry without waiting for an idle lease.
/// A lane that has moved on to a new attempt must keep its usual timeout.
#[cfg(feature = "logging")]
pub(crate) fn retry_restored(lane: &mut Lane<NativeEngine>, id: TransactionId) -> bool {
    let engine = lane.engine();
    engine.id == Some(id)
        && matches!(engine.phase, Phase::Preparing | Phase::Prepared)
        && !resolve_prepared(lane)
}

fn resolve_prepared(lane: &mut Lane<NativeEngine>) -> bool {
    let engine = lane.engine_mut();
    engine.last_progress = Instant::now();
    let Some(transaction) = engine.transaction.clone() else {
        return false;
    };
    let Ok(store) = engine.store() else {
        return false;
    };
    if let Ok(Some(outcome)) = decision(&store, &engine.network, &transaction, true) {
        if engine.complete(&transaction, outcome).is_ok() {
            lane.finish_external(outcome);
            return true;
        }
    }
    false
}

/// No participant worker or foreground request has started yet. A power
/// cut can leave even an acknowledged direct transaction between records.
/// Recover its locks, preserve an existing decision (or CAS Pending to Abort)
/// and publish its effects through the normal participant completion path.
#[cfg(feature = "logging")]
pub(crate) fn recover_local(
    store: &Arc<Store>,
    network: Arc<Network>,
    transaction: &Transaction,
) -> Result<()> {
    let mut participant = NativeEngine::new(store, network)?;
    participant.restore(transaction.id)?;
    let outcome = local_decision(store, transaction, true)?
        .ok_or_else(|| Error::new(ErrorCode::Unknown, "missing recovery decision"))?;
    participant.complete(transaction, outcome)?;
    Ok(())
}

/// Only the coordinator's authoritative journal may turn Pending into Abort.
/// Its atomic decision record races safely with the foreground Commit writer.
pub(crate) fn local_decision(
    store: &Store,
    transaction: &Transaction,
    resolve: bool,
) -> Result<Option<Outcome>> {
    transaction.validate()?;
    if transaction.id.coordinator != store.owner {
        return Err(Error::new(
            ErrorCode::Invalid,
            "wrong coordinator authority",
        ));
    }
    let entry = store.journal.lookup(transaction.id)?.ok_or_else(|| {
        Error::new(
            ErrorCode::Unknown,
            "coordinator registration is unavailable",
        )
    })?;
    if entry.transaction != *transaction || !entry.begun {
        return Err(Error::new(
            ErrorCode::Invalid,
            "coordinator descriptor mismatch",
        ));
    }
    if entry.decision.is_some() || !resolve {
        return Ok(entry.decision);
    }
    match store.journal.apply(&Record::Decide {
        transaction: transaction.clone(),
        outcome: Outcome::Abort,
    }) {
        Ok(entry) => Ok(entry.decision),
        Err(error) => store
            .journal
            .lookup(transaction.id)?
            .and_then(|e| e.decision)
            .map(Some)
            .ok_or(error),
    }
}
fn decision(
    store: &Store,
    network: &Network,
    transaction: &Transaction,
    resolve: bool,
) -> Result<Option<Outcome>> {
    if store.owner == transaction.id.coordinator {
        return local_decision(store, transaction, resolve);
    }
    let home = transaction
        .member(transaction.id.coordinator)
        .expect("validated coordinator");
    let mut failure = Error::new(ErrorCode::Unknown, "coordinator is unavailable");
    for endpoint in &crate::replication::recovery_endpoints(store, home.owner, &home.endpoints) {
        match network.call(
            endpoint,
            Message::TransactionOutcome {
                transaction: transaction.clone(),
                resolve,
            },
            Duration::from_secs(2),
        ) {
            Ok(Reply::TransactionOutcome { id, owner, outcome })
                if id == transaction.id && owner == home.owner =>
            {
                match outcome {
                    Ok(outcome) => return Ok(outcome),
                    Err(error) => failure = error,
                }
            }
            Ok(Reply::Error(error)) | Err(error) => failure = error,
            _ => failure = Error::new(ErrorCode::Transport, "decision reply identity mismatch"),
        }
    }
    // Refresh only after cached recovery addresses fail. Ordinary decisions
    // remain available without a manager round trip; the next retry can use
    // replacement replicas, and a failed refresh never invents an outcome.
    if let Some(membership) = store.membership.get() {
        let _ = membership.refresh(store);
    }
    Err(failure)
}

fn execute(
    store: &Store,
    protection: &Protection,
    participant: Option<&mut sto::Participant<'_>>,
    identity: Identity,
    action: &Action,
) -> Result<Value> {
    protection.check()?;
    let current = || {
        participant.ok_or_else(|| {
            Error::new(
                ErrorCode::Invalid,
                "snapshot participant has no current transaction",
            )
        })
    };
    match action {
        Action::ScanPage { access, request } => crate::scan::produce(
            store,
            protection,
            crate::scan::Source::Current(current()?),
            identity,
            access,
            request,
        ),
        Action::SnapshotScanPage {
            access,
            request,
            timestamp,
        } => crate::scan::produce(
            store,
            protection,
            crate::scan::Source::History(*timestamp),
            identity,
            access,
            request,
        ),
        Action::SnapshotGet {
            access,
            key,
            timestamp,
        } => {
            protection.point(access, key)?;
            store.history.check_route(access, *timestamp)?;
            let table = store.table(access.table)?;
            Ok(Value::Point {
                value: store.log.snapshot_get(table.log_id, key, *timestamp)?,
                commit_time: sto_core::clock::distributed::CommitTime::ZERO,
            })
        }
        Action::Get { access, key } => {
            protection.point(access, key)?;
            let table = store.table(access.table)?;
            let result = current()?.get(&table.tree, key).map_err(engine)?;
            Ok(Value::Point {
                value: result.value,
                commit_time: result.commit_time,
            })
        }
        Action::Scan {
            access,
            lower,
            upper,
            reverse,
            limit,
        } => {
            let participant = current()?;
            protection.range(access, lower, upper)?;
            let table = store.table(access.table)?;
            let mut lower = lower.clone();
            let mut upper = upper.clone();
            let mut rows = Vec::new();
            let mut read_dependency = MakoTimestamp::ZERO;
            let mut bytes = 0usize;
            while rows.len() < *limit {
                let page = participant
                    .scan(&table.tree, lower.as_ref(), upper.as_ref(), *reverse, 1)
                    .map_err(engine)?;
                read_dependency = read_dependency.max(page.read_dependency);
                let Some(row) = page.rows.into_iter().next() else {
                    break;
                };
                bytes = bytes
                    .saturating_add(row.key.len())
                    .saturating_add(row.value.len())
                    .saturating_add(36);
                if bytes > MAX_BYTES - 256 {
                    return Err(Error::new(
                        ErrorCode::Capacity,
                        "scan response exceeds RPC limit",
                    ));
                }
                if *reverse {
                    upper = Bound::Excluded(row.key.clone());
                } else {
                    lower = Bound::Excluded(row.key.clone());
                }
                rows.push(row);
            }
            let value = Value::Scan {
                rows: rows
                    .into_iter()
                    .map(|r| Row {
                        key: r.key,
                        value: r.value,
                        commit_time: r.commit_time,
                    })
                    .collect(),
                read_dependency,
            };
            // Refuse before terminal effects; the complete response adds a small
            // fixed identity/envelope overhead to the encoded value.
            if encode(&value)?.len() > MAX_BYTES - 256 {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "scan response exceeds RPC limit",
                ));
            }
            Ok(value)
        }
        Action::Stage { writes } => {
            let participant = current()?;
            for write in writes {
                protection.point(&write.access, &write.key)?;
                let table = store.table(write.access.table)?;
                let mutation = match write.mutation {
                    Mutation::Put => sto::Mutation::Put,
                    Mutation::Insert => sto::Mutation::Insert,
                    Mutation::Remove => sto::Mutation::Remove,
                };
                if !participant
                    .mutate(
                        &table.tree,
                        table.log_id,
                        mutation,
                        &write.key,
                        &write.value,
                        false,
                    )
                    .map_err(engine)?
                {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "remote insert/delete precondition failed",
                    ));
                }
            }
            Ok(Value::Done)
        }
        Action::Begin | Action::SnapshotBegin => Ok(Value::Done),
        Action::Timestamp | Action::Validate | Action::Install { .. } => Err(Error::new(
            ErrorCode::Invalid,
            "use the OCC prepare/decision protocol",
        )),
        Action::Abort => unreachable!("abort handled before borrowing participant"),
    }
}
