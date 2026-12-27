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
    journal::{Entry, Outcome, Record, Transaction, TransactionId},
    participant::Lane,
};

pub(crate) const IDLE_MILLIS: u64 = 30_000;

#[path = "catalog_extension.rs"]
mod catalog_extension;
#[path = "catalog_views.rs"]
mod catalog_views;

pub(crate) struct NativeEngine {
    worker: sto::Worker,
    store: Weak<Store>,
    network: Arc<Network>,
    protection: Option<Protection>,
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
    read_only_view: bool,
    exported_read_view: Option<sto_core::protocol::read_lease::Id>,
    exported_connection: Option<ConnectionLeaseId>,
    prior_read_views: Vec<sto_core::protocol::read_lease::Id>,
    prior_connections: Vec<ConnectionLeaseId>,
    pending_extension: Option<(sto_core::protocol::scope_set::Extension, crate::writer_claims::Readers)>,
    confirmed_extension: Option<sto_core::protocol::scope_set::Extension>,
    writer_claims: Vec<crate::writer_claims::Held>,
    reader_claim: Option<crate::writer_claims::Readers>,
    captured_view: bool,
    catalog_views: catalog_views::Views,
    staged_writes: bool,
    snapshot_only: bool,
}
impl NativeEngine {
    pub(crate) fn new(store: &Arc<Store>, network: Arc<Network>) -> Result<Self> {
        Ok(Self {
            worker: store.database.worker().map_err(engine)?,
            store: Arc::downgrade(store),
            network,
            protection: None,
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
            read_only_view: false,
            exported_read_view: None,
            exported_connection: None,
            prior_read_views: Vec::new(),
            prior_connections: Vec::new(),
            pending_extension: None,
            confirmed_extension: None,
            writer_claims: Vec::new(),
            reader_claim: None,
            captured_view: false,
            catalog_views: catalog_views::Views::default(),
            staged_writes: false,
            snapshot_only: false,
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
        self.confirm_exports(Outcome::Abort);
        self.catalog_views.clear();
        self.finish_writer()?;
        self.pending_extension.take();
        self.reader_claim.take();
        self.protection.take();
        Ok(())
    }
    fn writer_origin(&self) -> sto_core::protocol::read_lease::Origin {
        sto_core::protocol::read_lease::Origin {
            transaction: self.id.expect("claim has an original transaction"),
            participant_lease: self.lease.expect("claim has a participant lease"),
            term: self.term.expect("claim has an original term"),
        }
    }
    fn frozen_writers(&self) -> Result<Option<sto_core::protocol::journal::writers::Writers>> {
        if self.writer_claims.is_empty() { return Ok(None); }
        let writers = self.writer_claims.iter().map(|held| held.frozen()).collect::<Result<Vec<_>>>()?;
        sto_core::protocol::journal::writers::Writers::new(writers).map(Some)
    }
    fn restore_writers(
        store: &Store,
        origin: sto_core::protocol::read_lease::Origin,
        writers: Option<&sto_core::protocol::journal::writers::Writers>,
    ) -> Result<Vec<crate::writer_claims::Held>> {
        writers.into_iter().flat_map(|writers| writers.as_slice()).map(|writer| {
            store.writer_claims.restore(origin, writer.claim().clone(), writer.excludes_readers(), writer.excludes_connections())
        }).collect()
    }
    // Call only after confirmed physical install or abort. Remove each claim
    // only after its cleanup succeeds; a failure keeps the rest and fences admission.
    fn finish_writer(&mut self) -> Result<()> {
        if self.writer_claims.is_empty() { return Ok(()); }
        let store = self.store()?;
        let origin = self.writer_origin();
        while let Some(held) = self.writer_claims.last() {
            if let Err(error) = store.writer_claims.finish(held, origin) {
                store.fence(error.clone());
                if let Some(protection) = self.protection.take() { store.quarantine(protection); }
                return Err(error);
            }
            self.writer_claims.pop();
        }
        Ok(())
    }
    fn confirm_exports(&self, outcome: Outcome) {
        if self.exported_read_view.is_none() && self.exported_connection.is_none()
            && self.prior_read_views.is_empty() && self.prior_connections.is_empty()
            && self.catalog_views.exports().next().is_none()
            && self.catalog_views.connection_exports().next().is_none() { return; }
        if let Ok(store) = self.store() {
            let origin = self.writer_origin();
            for connection in self.prior_connections.iter().copied().chain(self.exported_connection).chain(self.catalog_views.connection_exports()) {
                let _ = store.connections.complete(connection, origin, outcome);
            }
            for (view, scope, log_id, writable) in self.catalog_views.exports() {
                // A read-only sibling cannot inherit the writer alias's own
                // publication allowance, even when both name the same catalog.
                let own_mutations = if outcome == Outcome::Commit && writable {
                    self.prepared_rows.as_ref().expect("committed alias has frozen redo")
                        .iter().filter(|row| row.table == log_id && row.key.starts_with(scope.prefix()))
                        .count() as u64
                } else { 0 };
                let _ = store.read_views.complete(view, origin, outcome, own_mutations);
            }
            if !self.prior_read_views.is_empty() || self.exported_read_view.is_some() {
                // An expired export does not change a known transaction outcome.
                // Every surviving export retains its original scopes and base.
                let own_mutations = if outcome == Outcome::Commit {
                    u64::try_from(self.prepared_rows.as_ref().expect("committed export has frozen redo").len())
                        .expect("prepared row count fits u64")
                } else { 0 };
                for view in self.prior_read_views.iter().copied().chain(self.exported_read_view) {
                    let _ = store.read_views.complete(view, origin, outcome, own_mutations);
                }
            }
        }
    }
    fn lock(
        &mut self,
        id: TransactionId,
        lease: u64,
        term: u32,
        read_only_view: bool,
    ) -> Result<TransactionValue> {
        if self.pending_extension.is_some() || self.catalog_views.pending() {
            return Err(Error::new(ErrorCode::Invalid, "catalog capture must confirm before prepare"));
        }
        self.catalog_views.check()?;
        if !sto_core::protocol::verified::admission::historical_prepare(self.snapshot_only) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot participant cannot prepare",
            ));
        }
        let store = self.store()?;
        if self.id == Some(id) {
            if let Some(timestamp) = self.proposal {
                if self.read_only_view != read_only_view {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "participant lock mode changed",
                    ));
                }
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
        if let Some(reader) = &self.reader_claim {
            reader.check(self.protection.as_ref().expect("executing epoch"))?;
        }
        for held in &self.writer_claims {
            if held.promotion_pending { return Err(Error::new(ErrorCode::Invalid, "writer promotion must confirm before locking")); }
            store.writer_claims.before_lock(held, self.writer_origin(), self.protection.as_ref().unwrap())?;
        }
        let mut participant = self.worker.resume_participant().map_err(engine)?;
        let result = (|| {
            if read_only_view {
                participant.seal_read_view()?;
            }
            participant.lock()?;
            participant.timestamp()
        })()
        .map_err(engine);
        participant.retain();
        let timestamp = result?;
        self.id = Some(id);
        self.lease = Some(lease);
        self.term = Some(term);
        self.proposal = Some(timestamp);
        self.read_only_view = read_only_view;
        self.phase = Phase::Locked;
        // Locked participants cannot serve application reads again. Exported
        // views retain their own Arc until every borrower finishes. Keeping an
        // otherwise unused read claim here would obstruct authority recovery
        // of the prepared writer that must resolve that very claim.
        self.pending_extension.take();
        self.reader_claim.take();
        self.last_progress = Instant::now();
        Ok(TransactionValue::Locked {
            timestamp,
            durable: store.journal.durable(),
        })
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
                    .prepared_rows(transaction.commit_time)
                    .map_err(engine)
            })();
            // Retain even if append or validation later refuses. Only a saved
            // Abort may release a participant after its prepare might be saved.
            participant.retain();
            let rows = result?;
            for held in &self.writer_claims {
                store.writer_claims.prepare(held, self.writer_origin(), self.protection.as_ref().unwrap())?;
            }
            self.prepared_rows = Some(rows);
            self.phase = core::begin_prepare(self.phase, true, true);
            self.transaction = Some(transaction.clone());
            self.receipt = receipt.cloned();
        }
        let rows = self.prepared_rows.as_ref().expect("frozen redo").clone();
        let record = match self.writer_claims.as_slice() {
            [] => Record::Prepare { transaction: transaction.clone(), rows, receipt: self.receipt.clone() },
            [held] => {
                if self.receipt.is_some() {
                    return Err(Error::new(ErrorCode::Invalid, "scoped writer cannot prepare a gateway receipt"));
                }
                if held.connection_exclusion.is_some() {
                    Record::PrepareConnectionExclusive { transaction: transaction.clone(), rows, writer: held.claim.clone() }
                } else if held.exclusion.is_some() {
                    Record::PrepareExclusive { transaction: transaction.clone(), rows, writer: held.claim.clone() }
                } else {
                    Record::PrepareWriter { transaction: transaction.clone(), rows, writer: held.claim.clone() }
                }
            }
            _ => {
                if self.receipt.is_some() {
                    return Err(Error::new(ErrorCode::Invalid, "scoped writer cannot prepare a gateway receipt"));
                }
                Record::PrepareCatalogs { transaction: transaction.clone(), rows, writers: self.frozen_writers()?.expect("nonempty writer claims") }
            }
        };
        store.journal.apply(&record)?;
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
        let current = self.id == Some(transaction.id)
            && self.lease == transaction.member(store.owner).map(|member| member.lease)
            && self.term == Some(transaction.commit_time.term().get());
        let saved = store.journal.lookup(transaction.id)?;
        if saved
            .as_ref()
            .is_some_and(|entry| entry.transaction != *transaction)
        {
            return Err(Error::new(ErrorCode::Invalid, "transaction ID reused"));
        }
        if let Some(saved) = saved
            .as_ref()
            .and_then(|e| e.participant.as_ref())
            .and_then(|p| p.outcome)
        {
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
        store.journal.apply(&Record::Complete {
            transaction: transaction.clone(),
            outcome,
        })?;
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
            // A Preparing state can resolve a saved Prepare whose reply was lost.
            self.phase = core::prepared(self.phase, true);
            self.phase = core::finish(self.phase, outcome.decision(), true, true);
            self.confirm_exports(outcome);
            self.catalog_views.clear();
            self.finish_writer()?;
            self.pending_extension.take();
        self.reader_claim.take();
            self.protection.take();
        }
        self.last_progress = Instant::now();
        Ok(TransactionValue::Completed(outcome))
    }
    pub(crate) fn restore(&mut self, entry: Entry) -> Result<()> {
        if !entry.unresolved() {
            return Ok(());
        }
        let store = self.store()?;
        let prepared = entry.participant.expect("unresolved participant");
        let saved_writers = prepared.saved_writers()?;
        let transaction = entry.transaction;
        store
            .term
            .fetch_max(transaction.commit_time.term().get(), Ordering::AcqRel);
        if self.retained {
            if self.transaction.as_ref() == Some(&transaction) {
                if self.frozen_writers()? != saved_writers {
                    return Err(Error::new(ErrorCode::Unknown, "saved prepared ownership differs from retained ownership"));
                }
                // Reacquire authority for a new term without dropping locks.
                self.protection = Some(store.protect_recovered()?);
                self.writer_claims = Self::restore_writers(&store, self.writer_origin(), saved_writers.as_ref())?;
                return Ok(());
            }
            self.abort_unprepared()?;
        }
        self.protection = Some(store.protect_recovered()?);
        let origin = sto_core::protocol::read_lease::Origin {
            transaction: transaction.id,
            participant_lease: transaction.member(store.owner).expect("recovered member").lease,
            term: transaction.commit_time.term().get(),
        };
        let writer_claims = Self::restore_writers(&store, origin, saved_writers.as_ref())?;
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
                .prepared_rows(transaction.commit_time)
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
        self.writer_claims = writer_claims;
        self.last_progress = Instant::now() - Duration::from_millis(IDLE_MILLIS + 1_000);
        if let Err(error) = &result {
            store.fence(error.clone());
        }
        result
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
    fn execute(&mut self, request: &Request, id: TransactionId, begin: bool) -> Result<Value> {
        if begin && request.action != Action::Abort && self.store()?.membership.get().is_some_and(|m|!m.origin(request.stream.node)) {
            return Err(Error::new(ErrorCode::RouteChanged,"coordinator is not active in the registry"));
        }
        let store = self.store()?;
        store.health()?;
        if begin {
            // A saved Abort may have arrived before the first data request.
            // Its tombstone must also fence late execution, not only Prepare.
            if store.journal.lookup(id)?.is_some_and(|entry| {
                entry.decision.is_some()
                    || entry.participant.as_ref().is_some_and(|p| p.outcome.is_some())
            }) {
                return Err(Error::new(ErrorCode::Conflict, "attempt already has a saved outcome"));
            }
            if self.retained {
                self.abort_unprepared()?;
            }
            self.protection.take();
            self.id = Some(id);
            self.lease = Some(request.identity.incarnation);
            self.term = Some(request.identity.term);
            self.transaction = None;
            self.proposal = None;
            self.prepared_rows = None;
            self.receipt = None;
            self.phase = Phase::Executing;
            self.staged_bytes = 0;
            self.read_only_view = false;
            self.exported_read_view = None;
            self.exported_connection = None;
            self.prior_read_views.clear();
            self.prior_connections.clear();
            self.pending_extension = None;
            self.confirmed_extension = None;
            self.writer_claims.clear();
            self.reader_claim = None;
            self.captured_view = false;
            self.catalog_views.clear();
            self.staged_writes = false;
            self.snapshot_only = false;
            store
                .term
                .fetch_max(request.identity.term, Ordering::AcqRel);
            if request.action != Action::Abort {
                self.protection = Some(store.protect()?);
                self.worker
                    .begin_participant(request.identity.term)
                    .map_err(engine)?
                    .retain();
                self.retained = true;
            }
        }
        self.last_progress = Instant::now();
        if request.action == Action::Abort {
            self.abort_unprepared()?;
            return Ok(Value::Done);
        }
        let historical = matches!(
            request.action,
            Action::SnapshotGet { .. } | Action::SnapshotScanPage { .. }
        );
        if !sto_core::protocol::verified::admission::historical_operation(
            self.snapshot_only,
            historical,
            self.staged_writes || self.captured_view,
            matches!(self.phase, Phase::Executing),
            matches!(
                request.action,
                Action::Stage { .. } | Action::Install { .. } | Action::Validate
                    | Action::CaptureReadView { .. } | Action::CaptureScopedReadView { .. }
                    | Action::CaptureCatalogReadView { .. } | Action::PrepareCatalogExtension { .. }
                    | Action::ConfirmCatalogExtension { .. } | Action::CancelCatalogExtension { .. }
            ),
        ) {
            self.abort_unprepared()?;
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot participant is read-only",
            ));
        }
        self.snapshot_only |= historical;
        let origin = self.writer_origin();
        let preflight = (|| {
            self.catalog_views.check()?;
            if self.catalog_views.writers_pending() && matches!(request.action,
                Action::AcquireWriter { .. } | Action::PromoteWriter { .. }
                | Action::ConfirmWriterPromotion { .. } | Action::RevertWriterPromotion { .. }
                | Action::CancelWriter { .. } | Action::ExcludeReaders { .. } | Action::ExcludeConnections { .. })
            {
                return Err(Error::new(ErrorCode::Invalid, "alias admission owns its pending claim changes"));
            }
            if !self.catalog_views.is_empty() && matches!(request.action, Action::Stage { .. }) {
                return Err(Error::new(ErrorCode::Invalid, "alias views require explicit catalog writer adoption before mutation"));
            }
            if self.pending_extension.is_some() && !matches!(request.action,
                Action::PrepareCatalogExtension { .. } | Action::ConfirmCatalogExtension { .. }
                | Action::CancelCatalogExtension { .. } | Action::Heartbeat { .. } | Action::CheckReadView { .. })
            {
                return Err(Error::new(ErrorCode::Invalid, "catalog extension is not confirmed"));
            }
            if let Some(reader) = &self.reader_claim {
                reader.check(self.protection.as_ref().expect("executing epoch"))?;
                reader.action(&request.action)?;
            }
            for held in &self.writer_claims {
                if !matches!(request.action, Action::CancelWriter { .. }) {
                    store.writer_claims.renew(held, origin, self.protection.as_ref().expect("executing epoch"))?;
                }
            }
            if let Action::Stage { writes } = &request.action {
                if self.writer_claims.iter().any(|held| held.promotion_pending) {
                    return Err(Error::new(ErrorCode::Invalid, "writer promotion must confirm before mutation"));
                }
                if !self.writer_claims.is_empty() && writes.iter().any(|write| {
                    write.access.table.warehouse != 0 || !self.writer_claims.iter().any(|held| {
                        write.access.table.table == held.claim.scope.table() && write.key.starts_with(held.claim.scope.prefix())
                    })
                }) {
                    return Err(Error::new(ErrorCode::Invalid, "mutation is outside the scoped writer claims"));
                }
            }
            Ok(())
        })();
        if let Err(error) = preflight {
            self.abort_unprepared()?;
            return Err(error);
        }
        if let Action::Stage { writes } = &request.action {
            self.staged_writes = true;
            let limit = if store.journal.durable() { sto_core::limits::MAX_TRANSACTION_BYTES }
                else { sto_core::protocol::journal::MAX_VOLATILE_PREPARE_BYTES };
            let bytes = writes.iter().fold(self.staged_bytes, |n, w| n.saturating_add(w.key.len()).saturating_add(w.value.len()));
            if bytes > limit {
                self.abort_unprepared()?;
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "cumulative staged values exceed transaction byte limit",
                ));
            }
            self.staged_bytes = bytes;
        }
        if matches!(request.action, Action::PrepareCatalogExtension { .. }
            | Action::ConfirmCatalogExtension { .. } | Action::CancelCatalogExtension { .. })
        {
            let result = self.catalog_extension(&store, origin, &request.action);
            if result.is_err() { self.abort_unprepared()?; }
            return result;
        }
        if let Action::CatalogView { owner, view, operation } = &request.action {
            let result = self.catalog_view(&store, *owner, request.identity, view, operation);
            if result.is_err() { self.abort_unprepared()?; }
            return result;
        }
        let mut participant = self.worker.resume_participant().map_err(engine)?;
        let protection = self.protection.as_ref().expect("executing epoch");
        let catalog_capture = match &request.action {
            Action::CaptureScopedReadView { owner, scope } => Some((*owner, scope.clone().into())),
            Action::CaptureCatalogReadView { owner, scopes } => Some((*owner, scopes.clone())),
            _ => None,
        };
        let result = if let Some((owner, scopes)) = catalog_capture {
            if owner != store.owner || (self.captured_view && self.reader_claim.is_none())
                || self.staged_writes || !self.writer_claims.is_empty()
            {
                Err(Error::new(ErrorCode::Invalid, "scoped reader requires its original effect-free capture"))
            } else {
                let capture = if self.reader_claim.is_some() { Ok(()) } else {
                    store.writer_claims.capture_readers(origin, &scopes, protection).map(|reader| {
                        self.reader_claim = Some(reader);
                    })
                };
                capture.and_then(|()| {
                    participant.capture_read_view().map_err(engine)?;
                    self.catalog_views.retain_original(&mut participant)?;
                    self.captured_view = true;
                    Ok(Value::Done)
                })
            }
        } else if let Action::AcquireWriter { owner, claim } = &request.action {
            if *owner != store.owner || !self.captured_view || self.staged_writes
                || self.writer_claims.iter().any(|held| held.claim.scope == claim.scope && held.claim != *claim)
            {
                Err(Error::new(ErrorCode::Invalid, "writer claim requires its captured, effect-free participant and fixed scope/mode"))
            } else {
                let mut claims: Vec<_> = self.writer_claims.iter().map(|held| held.claim.clone()).collect();
                if !claims.iter().any(|prior| prior.scope == claim.scope) { claims.push(claim.clone()); }
                sto_core::protocol::write_reservations::ClaimSet::new(claims).and_then(|_| store.writer_claims.acquire(origin, claim, protection)).and_then(|acquisition| {
                    if let sto_core::protocol::write_reservations::Acquisition::Granted(id) = acquisition {
                        if let Some(held) = self.writer_claims.iter().find(|held| held.claim.scope == claim.scope) {
                            if held.id != id { return Err(Error::new(ErrorCode::Fatal, "writer reacquisition changed its identity")); }
                        } else {
                            self.writer_claims.push(crate::writer_claims::Held { id, claim: claim.clone(), promotion_pending: false, exclusion: None, exclusion_source: None, exclusion_alias: None, connection_exclusion: None, connection_source: None });
                        }
                    }
                    protection.check()?;
                    Ok(Value::WriterClaim(acquisition))
                })
            }
        } else if let Action::ExcludeReaders { owner, scope, source } = &request.action {
            (|| {
                if *owner != store.owner || self.reader_claim.as_ref().is_none_or(|reader| reader.find(scope).is_none()) {
                    return Err(Error::new(ErrorCode::Invalid, "reader exclusion requires its original scoped capture"));
                }
                let held = self.writer_claims.iter_mut().find(|held| held.claim.scope == *scope).ok_or_else(|| Error::new(ErrorCode::Invalid, "reader exclusion requires a writer"))?;
                if held.claim.scope != *scope {
                    return Err(Error::new(ErrorCode::Invalid, "reader exclusion scope changed"));
                }
                // Borrow the View before entering Claims. A saved gate keeps its
                // exact exemption even after the source lease has closed.
                let view = if held.exclusion.is_none() {
                    source.map(|id| store.read_views.get(id)).transpose()?
                } else { None };
                let reader = view.as_ref().map(|view| view.completed_reader(scope)).transpose()?;
                let admission = store.writer_claims.exclude(held, origin, *source, reader.as_deref(), protection)?;
                protection.check()?;
                Ok(Value::ReaderExclusion(admission))
            })()
        } else if let Action::ExcludeConnections { owner, scope, source } = &request.action {
            (|| {
                if *owner != store.owner || self.reader_claim.as_ref().is_none_or(|reader| reader.find(scope).is_none()) {
                    return Err(Error::new(ErrorCode::Invalid, "connection exclusion requires its original scoped capture"));
                }
                let held = self.writer_claims.iter_mut().find(|held| held.claim.scope == *scope).ok_or_else(|| Error::new(ErrorCode::Invalid, "connection exclusion requires a writer"))?;
                if held.claim.scope != *scope {
                    return Err(Error::new(ErrorCode::Invalid, "connection exclusion scope changed"));
                }
                // Completed membership is borrowed before entering Claims. A
                // retained gate keeps the exact exemption after lease closure.
                let connection = if held.connection_exclusion.is_none() {
                    source.map(|id| store.connections.get(id)).transpose()?
                } else { None };
                let claim = connection.as_ref().map(|connection| connection.claim(scope)).transpose()?;
                let admission = store.writer_claims.exclude_connections(held, origin, *source, claim, protection)?;
                protection.check()?;
                Ok(Value::ConnectionExclusion(admission))
            })()
        } else if let Action::PromoteWriter { owner, claim } = &request.action {
            if *owner != store.owner || !self.captured_view
                || claim.mode != sto_core::protocol::write_reservations::Mode::Reserved
            {
                Err(Error::new(ErrorCode::Invalid, "promotion requires its captured owner and Reserved mode"))
            } else if let Some(held) = self.writer_claims.iter_mut().find(|held| held.claim.scope == claim.scope) {
                if held.claim.scope != claim.scope {
                    Err(Error::new(ErrorCode::Invalid, "writer promotion scope changed"))
                } else {
                    store.writer_claims.promote(held, origin, protection).and_then(|acquisition| {
                        protection.check()?;
                        Ok(Value::WriterClaim(acquisition))
                    })
                }
            } else {
                Err(Error::new(ErrorCode::Invalid, "writer promotion requires existing Shared ownership"))
            }
        } else if let Action::ConfirmWriterPromotion { id } | Action::RevertWriterPromotion { id } = &request.action {
            if let Some(held) = self.writer_claims.iter_mut().find(|held| held.id == *id) {
                if held.id != *id {
                    Err(Error::new(ErrorCode::Conflict, "writer promotion identity changed"))
                } else {
                    let result = if matches!(request.action, Action::ConfirmWriterPromotion { .. }) {
                        store.writer_claims.confirm_promotion(held, origin, protection)
                    } else { store.writer_claims.revert_promotion(held, origin, protection) };
                    result.and_then(|()| { protection.check()?; Ok(Value::Done) })
                }
            } else { Err(Error::new(ErrorCode::Conflict, "writer claim is missing")) }
        } else if let Action::CancelWriter { id } = &request.action {
            if let Some(index) = self.writer_claims.iter().position(|held| held.id == *id) {
                store.writer_claims.cancel(&self.writer_claims[index], origin, !self.staged_writes).map(|()| {
                    self.writer_claims.remove(index);
                    Value::Done
                })
            } else {
                Err(Error::new(ErrorCode::Conflict, "writer claim is missing or cancellation identity changed"))
            }
        } else if let Action::ExportConnectionLease { owner } = &request.action {
            (|| {
                let invalid = || Error::new(ErrorCode::Invalid, "connection export requires its original scoped capture");
                let reader = self.reader_claim.as_ref().ok_or_else(invalid)?;
                if *owner != store.owner || !self.captured_view
                    || !matches!(self.phase, Phase::Executing) || self.snapshot_only
                {
                    return Err(invalid());
                }
                if let Some(connection) = self.exported_connection {
                    return store.connections.renew(connection).map(|()| Value::ConnectionLease(connection));
                }
                store.connections.export(&store, protection, origin, reader).map(|connection| {
                    // Cache before any subsequent authority check or response.
                    self.exported_connection = Some(connection);
                    Value::ConnectionLease(connection)
                })
            })()
        } else if let Action::ExportReadView { owner } = &request.action {
            if *owner != store.owner {
                Err(Error::new(ErrorCode::Invalid, "read-view physical owner mismatch"))
            } else if let Some(view) = self.exported_read_view {
                store.read_views.renew(view).map(|()| Value::OwnedReadView(view))
            } else {
                let origin = sto_core::protocol::read_lease::Origin {
                    transaction: id, participant_lease: request.identity.incarnation, term: request.identity.term,
                };
                store.read_views.export(&mut participant, protection, origin, self.reader_claim.clone()).map(|view| {
                    self.exported_read_view = Some(view);
                    Value::OwnedReadView(view)
                })
            }
        } else {
            execute(&store, protection, &mut participant, request.identity, &request.action)
                .and_then(|value| {
                    if matches!(request.action, Action::CaptureReadView { .. }) { self.captured_view = true; }
                    if matches!(request.action, Action::Heartbeat { .. }) {
                        for view in self.prior_read_views.iter().copied().chain(self.exported_read_view) {
                            store.read_views.renew(view)?;
                        }
                        for (view, _, _, _) in self.catalog_views.exports() {
                            store.read_views.renew(view)?;
                        }
                        for connection in self.prior_connections.iter().copied().chain(self.exported_connection).chain(self.catalog_views.connection_exports()) {
                            store.connections.renew(connection)?;
                        }
                    }
                    Ok(value)
                })
        };
        participant.retain();
        let result = result.and_then(|value| {
            if let Some(reader) = &self.reader_claim { reader.check(protection)?; }
            Ok(value)
        });
        if result.is_err() {
            self.abort_unprepared()?;
        }
        result
    }
}
impl Drop for NativeEngine {
    fn drop(&mut self) {
        let frozen = matches!(self.phase, Phase::Preparing | Phase::Prepared);
        if frozen {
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
        let aborted = self.worker.abort().map_err(engine);
        if aborted.is_ok() && !frozen { let _ = self.finish_writer(); }
        if let Err(error) = aborted {
            if !self.writer_claims.is_empty() {
                if let Some(store) = self.store.upgrade() {
                    store.fence(error);
                    if let Some(protection) = self.protection.take() { store.quarantine(protection); }
                }
            }
        }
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
            TransactionAction::Lock | TransactionAction::LockReadView => {
                if !current {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "lock does not own this attempt",
                    ));
                }
                lane.engine_mut()
                    .lock(request.id, request.lease, request.term, matches!(request.action, TransactionAction::LockReadView))
            }
            TransactionAction::Prepare(transaction)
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
                if matches!(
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
    if engine.last_progress.elapsed() < Duration::from_millis(IDLE_MILLIS) {
        return;
    }
    if engine.retained && matches!(engine.phase, Phase::Executing | Phase::Locked) {
        if engine.abort_unprepared().is_ok() {
            lane.finish_external(Outcome::Abort);
        }
        return;
    }
    if !matches!(engine.phase, Phase::Preparing | Phase::Prepared) {
        return;
    }
    engine.last_progress = Instant::now();
    let Some(transaction) = engine.transaction.clone() else {
        return;
    };
    let Ok(store) = engine.store() else {
        return;
    };
    if let Ok(Some(outcome)) = decision(&store, &engine.network, &transaction, true) {
        if engine.complete(&transaction, outcome).is_ok() {
            lane.finish_external(outcome);
        }
    }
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
    participant: &mut sto::Participant<'_>,
    identity: Identity,
    action: &Action,
) -> Result<Value> {
    protection.check()?;
    match action {
        Action::ScanPage { access, request } => crate::scan::produce(
            store,
            protection,
            participant,
            identity,
            access,
            request,
            None,
        ),
        Action::SnapshotScanPage {
            access,
            request,
            timestamp,
        } => crate::scan::produce(
            store,
            protection,
            participant,
            identity,
            access,
            request,
            Some(*timestamp),
        ),
        Action::SnapshotGet {
            access,
            key,
            timestamp,
        } => {
            protection.point(access, key)?;
            let table = store.table(access.table)?;
            Ok(Value::Point {
                value: store.log.snapshot_get(table.log_id, key, *timestamp)?,
                commit_time: sto_core::clock::distributed::CommitTime::ZERO,
            })
        }
        Action::Get { access, key } => {
            protection.point(access, key)?;
            let table = store.table(access.table)?;
            let result = participant.get(&table.tree, key).map_err(engine)?;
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
        Action::CaptureReadView { owner } | Action::CheckReadView { owner }
        | Action::Heartbeat { owner } => {
            if *owner != store.owner {
                return Err(Error::new(ErrorCode::Invalid, "read-view physical owner mismatch"));
            }
            match action {
                Action::CaptureReadView { .. } => {
                    participant.capture_read_view().map_err(engine)?;
                    Ok(Value::Done)
                }
                Action::CheckReadView { .. } => {
                    participant.check_read_view().map(Value::ReadView).map_err(engine)
                }
                _ => Ok(Value::Done),
            }
        }
        Action::CatalogView { .. } => Err(Error::new(ErrorCode::Invalid, "alias capture requires its owning participant")),
        Action::Begin => Ok(Value::Done),
        Action::ExportReadView { .. } => Err(Error::new(ErrorCode::Invalid, "export requires its owning participant")),
        Action::ExportConnectionLease { .. } => Err(Error::new(ErrorCode::Invalid, "connection export requires its owning participant")),
        Action::PrepareCatalogExtension { .. } | Action::ConfirmCatalogExtension { .. } | Action::CancelCatalogExtension { .. } |
        Action::CaptureScopedReadView { .. } | Action::CaptureCatalogReadView { .. } | Action::ExcludeReaders { .. } | Action::ExcludeConnections { .. } => Err(Error::new(ErrorCode::Invalid, "scoped capture requires its owning participant")),
        Action::AcquireWriter { .. } | Action::CancelWriter { .. }
        | Action::PromoteWriter { .. } | Action::ConfirmWriterPromotion { .. }
        | Action::RevertWriterPromotion { .. } => Err(Error::new(ErrorCode::Invalid, "writer claim requires its owning participant")),
        Action::Timestamp | Action::Validate | Action::Install { .. } => Err(Error::new(
            ErrorCode::Invalid,
            "use the OCC prepare/decision protocol",
        )),
        Action::Abort => unreachable!("abort handled before borrowing participant"),
    }
}
