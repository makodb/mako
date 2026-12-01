//! Distributed OCC coordinator over service-owned participants.
use crate::{
    rpc::Network,
    storage::{Protection, Store},
    wire::*,
};
use mako_storage_api as sto;
use std::{collections::BTreeMap, io::Read, sync::Arc, time::{Duration, Instant}};
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::{
    commit::{self, Effects},
    journal::{self, Outcome, Record},
    remote::Remotes,
};

pub use crate::wire::Target;
#[path = "connection_exclusion_client.rs"]
mod connection_exclusion_client;

pub struct Client {
    network: Arc<Network>,
    endpoints: Arc<BTreeMap<u32, String>>,
    replicas: BTreeMap<u32, ReplicaSet>,
    stream: Stream,
    incarnation: u64,
    attempt: u64,
    term: u32,
    timeout: Duration,
    fenced: bool,
}
impl Client {
    pub fn new(
        network: Arc<Network>,
        endpoints: BTreeMap<u32, String>,
        stream: Stream,
        term: u32,
        timeout: Duration,
    ) -> Result<Self> {
        if timeout.is_zero() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid term or RPC deadline",
            ));
        }
        let mut nonce = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut nonce))
            .map_err(|e| Error::new(ErrorCode::Fatal, format!("client incarnation: {e}")))?;
        let incarnation = u64::from_ne_bytes(nonce).max(1);
        Ok(Self {
            network,
            endpoints: Arc::new(endpoints),
            replicas: BTreeMap::new(),
            stream,
            incarnation,
            attempt: 0,
            term,
            timeout,
            fenced: false,
        })
    }
    /// Identity of the last begin attempt, including an uncertain begin failure.
    pub fn last_attempt_id(&self) -> journal::TransactionId {
        journal::TransactionId {
            coordinator: self.stream.node,
            worker: self.stream.worker,
            incarnation: self.incarnation,
            attempt: self.attempt,
        }
    }
    pub fn is_fenced(&self) -> bool {
        self.fenced
    }
    pub fn set_replicas(&mut self, owner: u32, replicas: ReplicaSet) -> Result<()> {
        if replicas.endpoints.is_empty() {
            return Err(Error::new(ErrorCode::Invalid, "empty replica group"));
        }
        self.replicas.insert(owner, replicas);
        Ok(())
    }
    /// Resolve the saved attempt without executing its body again. A missing
    /// registration remains Unknown. An available authority can choose Abort
    /// only while Pending; a saved Commit is completed at every participant.
    pub fn resolve(&mut self, store: Arc<Store>, id: journal::TransactionId) -> Result<Outcome> {
        if id.coordinator != store.owner
            || id.coordinator != self.stream.node
            || id.worker != self.stream.worker
            || id.incarnation != self.incarnation
            || id.attempt != self.attempt
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "transaction does not identify this client's last attempt",
            ));
        }
        let outcome = resolve_transaction(self.network.clone(), store, id, self.timeout)?;
        self.fenced = false;
        Ok(outcome)
    }
    pub fn begin<'a, 'worker>(
        &'a mut self,
        store: Arc<Store>,
        worker: &'worker mut sto::Worker,
    ) -> Result<Transaction<'a, 'worker>> {
        if self.fenced {
            return Err(Error::new(
                ErrorCode::Unknown,
                "client has an unresolved outcome or remote cleanup",
            ));
        }
        if store.owner != self.stream.node {
            return Err(Error::new(
                ErrorCode::Invalid,
                "client stream belongs to another shard",
            ));
        }
        if !worker.belongs_to(&store.database) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "worker belongs to another database",
            ));
        }
        self.attempt = self
            .attempt
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "transaction attempt exhausted"))?;
        let protection = store.protect_coordinator()?;
        let service = crate::receiver::ParticipantService::for_store(&store, self.network.clone())?;
        let endpoint = service.endpoint(&store)?;
        let transport = Arc::new(crate::receiver::LocalTransport {
            service,
            network: self.network.clone(),
            endpoint: endpoint.clone(),
            owner: store.owner,
        });
        let registry = store.membership.get().map(|m| m.snapshot());
        let mut endpoints = registry
            .as_ref()
            .map_or_else(|| (*self.endpoints).clone(), |r| r.endpoints());
        let replicas = registry
            .as_ref()
            .map_or_else(|| self.replicas.clone(), |r| r.replicas());
        endpoints.insert(store.owner, endpoint);
        let mut remotes = Remotes::new(
            transport,
            Arc::new(endpoints),
            replicas,
            self.stream,
            Identity {
                incarnation: self.incarnation,
                attempt: self.attempt,
                sequence: 0,
                term: self.term,
            },
            store.log.clone(),
            self.timeout,
        );
        if let Err(error) = remotes.call(store.owner, Action::Begin) {
            if remotes.abort().is_err() {
                self.fenced = true;
            }
            return Err(error);
        }
        Ok(Transaction {
            worker: std::marker::PhantomData,
            finished: false,
            remotes,
            store,
            protection: Some(protection),
            client_fenced: &mut self.fenced,
            failed: None,
            receipt: None,
            retain_snapshot: false,
            accessed: false,
            writes: false,
            writer_admitted: false,
            writer_claim: None,
            read_view: None,
            read_scopes: None,
            exclusion_source: None,
            connection_source: None,
            read_view_requested: false,
            exported_read_view: None,
            exported_connection: None,
            last_read_view_heartbeat: Instant::now(),
            network: self.network.clone(),
            timeout: self.timeout,
            read_snapshot: None,
        })
    }
    /// A body error runs cleanup before returning. Unknown outcomes and failed
    /// cleanup fence this stream; callers cannot retry it.
    pub fn run<T>(
        &mut self,
        store: Arc<Store>,
        worker: &mut sto::Worker,
        body: impl FnOnce(&mut Transaction<'_, '_>) -> Result<T>,
    ) -> Result<T> {
        let mut transaction = self.begin(store, worker)?;
        match body(&mut transaction) {
            Ok(value) => {
                transaction.commit()?;
                Ok(value)
            }
            Err(error) => {
                transaction.abort()?;
                Err(error)
            }
        }
    }
}

/// Complete a saved coordinator decision without the original Client object.
/// Callers must not resolve an attempt concurrently with its live body/commit.
/// A missing registration remains Unknown and is never treated as an abort.
pub fn resolve_transaction(
    network: Arc<Network>,
    store: Arc<Store>,
    id: journal::TransactionId,
    timeout: Duration,
) -> Result<Outcome> {
    use sto_core::protocol::contracts::Transport;
    if id.coordinator != store.owner || timeout.is_zero() {
        return Err(Error::new(
            ErrorCode::Invalid,
            "wrong coordinator or deadline",
        ));
    }
    let service = crate::receiver::ParticipantService::for_store(&store, network.clone())?;
    service.recover()?;
    let transaction = store
        .journal
        .lookup(id)?
        .ok_or_else(|| Error::new(ErrorCode::Unknown, "transaction registration unavailable"))?
        .transaction;
    let outcome = crate::prepared::local_decision(&store, &transaction, true)?
        .ok_or_else(|| Error::new(ErrorCode::Unknown, "decision is unavailable"))?;
    let endpoint = service.endpoint(&store)?;
    let transport = crate::receiver::LocalTransport {
        service,
        network: network.clone(),
        endpoint: endpoint.clone(),
        owner: store.owner,
    };
    let mut failure = None;
    for member in &transaction.members {
        if member.owner != store.owner
            && store
                .membership
                .get()
                .is_some_and(|m| m.retired(member.owner))
        {
            continue;
        }
        let endpoints = if member.owner == store.owner {
            vec![endpoint.clone()]
        } else {
            crate::replication::recovery_endpoints(&store, member.owner, &member.endpoints)
        };
        let mut acknowledged = false;
        let mut last = Error::new(ErrorCode::Unknown, "participant is unavailable");
        for address in endpoints {
            let message = Message::Transaction(TransactionRequest {
                id,
                lease: member.lease,
                term: transaction.commit_time.term().get(),
                action: TransactionAction::Decide {
                    transaction: transaction.clone(),
                    outcome,
                },
            });
            match transport.call(&address, message, timeout) {
                Ok(Reply::Transaction(reply)) if reply.id == id && reply.owner == member.owner => {
                    match reply.result {
                        Ok(TransactionValue::Completed(saved)) if saved == outcome => {
                            acknowledged = true;
                            break;
                        }
                        Err(error) => last = error,
                        _ => last = Error::new(ErrorCode::Unknown, "completion reply mismatch"),
                    }
                }
                Ok(Reply::Error(error)) | Err(error) => last = error,
                _ => last = Error::new(ErrorCode::Unknown, "completion reply identity mismatch"),
            }
        }
        if !acknowledged {
            failure.get_or_insert(last);
        }
    }
    if let Some(error) = failure {
        if let Some(membership) = store.membership.get() {
            let _ = membership.refresh(&store);
        }
        return Err(Error::new(
            ErrorCode::Unknown,
            format!("saved {outcome:?}; completion pending: {error}"),
        ));
    }
    store.release_quarantine(id);
    Ok(outcome)
}

pub struct Transaction<'client, 'worker> {
    worker: std::marker::PhantomData<&'worker mut sto::Worker>,
    finished: bool,
    remotes: Remotes,
    store: Arc<Store>,
    protection: Option<Protection>,
    client_fenced: &'client mut bool,
    // A failed operation cannot be ignored to publish a partial transaction.
    failed: Option<Error>,
    receipt: Option<GatewayReceipt>,
    retain_snapshot: bool,
    accessed: bool,
    writes: bool,
    writer_admitted: bool,
    writer_claim: Option<sto_core::protocol::write_reservations::Claim>,
    read_view: Option<Vec<u32>>,
    read_scopes: Option<sto_core::protocol::scope_set::ScopeSet>,
    exclusion_source: Option<(Arc<crate::retained_client::RetainedReadView>, BTreeMap<u32, sto_core::protocol::read_lease::Id>)>,
    connection_source: Option<(Arc<crate::retained_connection::RetainedConnection>, BTreeMap<u32, ConnectionLeaseId>)>,
    read_view_requested: bool,
    last_read_view_heartbeat: Instant,
    exported_read_view: Option<Arc<crate::retained_client::RetainedReadView>>,
    exported_connection: Option<Arc<crate::retained_connection::RetainedConnection>>,
    network: Arc<Network>,
    timeout: Duration,
    read_snapshot: Option<ReadSnapshot>,
}
impl Transaction<'_, '_> {
    /// Export membership from the current certified SQL capture. Completion
    /// releases the lane and all data/epoch pins while the connection remains.
    pub fn export_connection(&mut self) -> Result<Arc<crate::retained_connection::RetainedConnection>> {
        self.attempt(|this| {
            if let Some(connection) = &this.exported_connection { return Ok(connection.clone()); }
            if this.writes || this.read_scopes.is_none() {
                return Err(Error::new(ErrorCode::Invalid, "connection export requires captured SQL before native writes"));
            }
            let owners = this.read_view.as_ref().ok_or_else(|| Error::new(ErrorCode::Invalid, "connection export requires a certified view"))?;
            let authority = this.store.connection_authority(this.protection.as_ref().expect("transaction epoch"))?;
            let remotes = this.remotes.export_connections(owners)?;
            let connection = Arc::new(crate::retained_connection::RetainedConnection::new(remotes, authority, this.timeout, this.read_scopes.as_ref().expect("captured SQL scope").clone()));
            this.exported_connection = Some(connection.clone());
            Ok(connection)
        })
    }
    /// Preserve this certified base beyond transaction completion. Export before
    /// staging native writes; staged SQL effects remain private until commit.
    /// Repeated exports share one owner and never open replacement snapshots.
    pub fn export_read_view(&mut self) -> Result<Arc<crate::retained_client::RetainedReadView>> {
        self.attempt(|this| {
            if let Some(view) = &this.exported_read_view { return Ok(view.clone()); }
            if this.writes { return Err(Error::new(ErrorCode::Invalid, "export must precede native writes")); }
            let owners = this.read_view.as_ref().ok_or_else(|| Error::new(
                ErrorCode::Invalid, "export requires a certified read view"))?;
            let remotes = this.remotes.export_read_views(owners)?;
            let view = Arc::new(crate::retained_client::RetainedReadView::new(
                remotes, this.protection.as_ref().expect("transaction epoch").clone(),
                this.store.owner, this.store.migration, this.timeout, this.read_scopes.clone(),
            ));
            this.exported_read_view = Some(view.clone());
            Ok(view)
        })
    }
    /// Capture every owner in this transaction's fixed endpoint/replica map,
    /// then certify the complete view before any data access. Repeating this
    /// operation retains the original view. Start deferred SQL transactions
    /// only at their first storage access, not at BEGIN DEFERRED itself.
    pub fn capture_read_view(&mut self) -> Result<()> {
        self.capture_view(None)
    }
    /// Capture the fixed SQL table/prefix on every original owner before access.
    pub fn capture_scoped_read_view(
        &mut self,
        scope: sto_core::protocol::write_reservations::Scope,
    ) -> Result<()> {
        self.capture_view(Some(scope.into()))
    }
    /// Capture one certified view authorized for independent catalog scopes.
    /// This is initial capture only; changing a live collection is refused.
    pub fn capture_catalog_read_view(&mut self, scopes: sto_core::protocol::scope_set::ScopeSet) -> Result<()> {
        self.capture_view(Some(scopes))
    }
    fn capture_view(
        &mut self,
        scope: Option<sto_core::protocol::scope_set::ScopeSet>,
    ) -> Result<()> {
        self.attempt(|this| {
            if this.read_snapshot.is_some() {
                return Err(Error::new(ErrorCode::Invalid, "historical reads cannot capture a certified view"));
            }
            if this.read_view.is_some() {
                if this.read_scopes != scope {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "captured reader scope changed",
                    ));
                }
                return this.maintain_read_view();
            }
            if this.accessed {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "read view must precede data access",
                ));
            }
            this.read_view_requested = true;
            this.read_scopes = scope;
            this.read_view = Some(match &this.read_scopes {
                Some(scope) => this.remotes.capture_catalog_read_view(scope)?,
                None => this.remotes.capture_read_view()?,
            });
            this.last_read_view_heartbeat = Instant::now();
            Ok(())
        })
    }
    pub fn read_view_is_current(&mut self) -> Result<bool> {
        self.attempt(|this| {
            let owners = this.read_view.as_ref().ok_or_else(|| {
                Error::new(ErrorCode::Invalid, "transaction has no captured read view")
            })?;
            this.remotes.read_view_is_current(owners)
        })
    }
    /// Admit private writer work while the original view is current. Admission
    /// persists through staging and savepoints, but creates no physical write
    /// or reservation. Later flush still uses normal per-key/range OCC checks.
    pub fn admit_write(&mut self) -> Result<bool> {
        self.attempt(|this| {
            if this.writer_admitted { return Ok(true); }
            let owners = this.read_view.as_ref().ok_or_else(|| Error::new(
                ErrorCode::Invalid, "write admission requires a captured view"))?;
            if !this.remotes.read_view_is_current(owners)? { return Ok(false); }
            this.writer_admitted = true;
            Ok(true)
        })
    }
    /// Initial writer admission over an opaque table/prefix on every captured
    /// owner. Refusals keep the original reader; errors poison the attempt.
    /// A Shared writer can promote within the same scope, preserving private
    /// effects on a typed refusal. Confirm every owner before exposing Reserved.
    /// Success must arrive within half the native idle lease, including reply
    /// delivery. A late reply poisons the attempt and requires ordinary abort.
    pub fn admit_scoped_write(
        &mut self,
        claim: sto_core::protocol::write_reservations::Claim,
    ) -> Result<sto_core::protocol::write_reservations::Admission> {
        use sto_core::protocol::write_reservations::{Acquisition, Admission, Mode};
        self.attempt(|this| {
            let started = Instant::now();
            let admission = (|| {
                // Sticky admission still requires live participants. Reservation-
                // only traffic must renew leases just like data access does.
                this.maintain_read_view()?;
                if let Some(prior) = &this.writer_claim {
                    if *prior == claim {
                        return Ok(Admission::Admitted);
                    }
                    if prior.scope == claim.scope
                        && prior.mode == Mode::Shared
                        && claim.mode == Mode::Reserved
                    {
                        return this.promote_writer_claims(claim);
                    }
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "admitted writer cannot change scope or weaken its mode",
                    ));
                }
                if this.writer_admitted || this.writes {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "scoped admission must precede exposed writer work",
                    ));
                }
                let owners = this.read_view.clone().ok_or_else(|| {
                    Error::new(
                        ErrorCode::Invalid,
                        "scoped writer requires a captured read view",
                    )
                })?;
                let admission = this.remotes.read_view_admission(&owners)?;
                if admission != Admission::Admitted {
                    return Ok(admission);
                }
                let mut acquired = Vec::new();
                for &owner in &owners {
                    let Value::WriterClaim(result) = this.remotes.call(
                        owner,
                        Action::AcquireWriter {
                            owner,
                            claim: claim.clone(),
                        },
                    )?
                    else {
                        return Err(Error::new(
                            ErrorCode::Transport,
                            "missing writer claim result",
                        ));
                    };
                    match result {
                        Acquisition::Granted(id) => {
                            if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                                return Err(Error::new(
                                    ErrorCode::Transport,
                                    "invalid writer claim identity",
                                ));
                            }
                            acquired.push(id);
                        }
                        Acquisition::Conflict | Acquisition::Capacity => {
                            this.retract_writer_claims(&acquired)?;
                            return Ok(if result == Acquisition::Conflict {
                                Admission::WriterBusy
                            } else {
                                Admission::Capacity
                            });
                        }
                    }
                }
                let admission = this.remotes.read_view_admission(&owners)?;
                if admission != Admission::Admitted {
                    this.retract_writer_claims(&acquired)?;
                    return Ok(admission);
                }
                this.writer_claim = Some(claim);
                this.writer_admitted = true;
                Ok(Admission::Admitted)
            })()?;
            if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "writer admission reply exceeded the participant lease budget",
                ));
            }
            Ok(admission)
        })
    }
    /// Retain the exact completed source before exposing a SQL successor. This
    /// does not refresh the candidate's snapshot or admit reader exclusion.
    pub fn bind_exclusion_source(
        &mut self,
        source: Arc<crate::retained_client::RetainedReadView>,
    ) -> Result<()> {
        self.attempt(|this| {
            if let Some((prior, _)) = &this.exclusion_source {
                return if Arc::ptr_eq(prior, &source) {
                    Ok(())
                } else {
                    Err(Error::new(ErrorCode::Invalid, "successor source changed"))
                };
            }
            if this.accessed || this.writes {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "source transfer must precede successor access",
                ));
            }
            let scope = this.read_scopes.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "source transfer requires scoped capture",
                )
            })?;
            let owners = this.read_view.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "source transfer requires a certified view",
                )
            })?;
            let sources = source.exclusion_sources(scope, owners)?;
            this.exclusion_source = Some((source, sources));
            Ok(())
        })
    }
    /// Request exclusion on every original owner. Pending/Capacity retain all
    /// partial gates and private effects; errors poison this exact attempt.
    pub fn exclude_readers(&mut self) -> Result<sto_core::protocol::reader_exclusion::Admission> {
        self.attempt(|this| {
            let started = Instant::now();
            this.maintain_read_view()?;
            let claim = this.writer_claim.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "reader exclusion requires Reserved ownership",
                )
            })?;
            if claim.mode != sto_core::protocol::write_reservations::Mode::Reserved
                || this.read_scopes.as_ref().is_none_or(|scopes| !scopes.contains_scope(&claim.scope))
            {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "reader exclusion requires the captured Reserved scope",
                ));
            }
            let owners = this.read_view.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "reader exclusion requires a certified view",
                )
            })?;
            let sources = this.exclusion_source.as_ref().map(|(_, sources)| sources);
            let admission = this
                .remotes
                .exclude_readers(owners, &claim.scope, sources)?;
            if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "reader exclusion reply exceeded the participant lease budget",
                ));
            }
            Ok(admission)
        })
    }
    fn retract_writer_claims(
        &mut self,
        acquired: &[sto_core::protocol::write_reservations::Id],
    ) -> Result<()> {
        let mut failure = None;
        for &id in acquired {
            let result = self
                .remotes
                .call(id.owner, Action::CancelWriter { id })
                .and_then(|reply| {
                    if reply == Value::Done {
                        Ok(())
                    } else {
                        Err(Error::new(
                            ErrorCode::Transport,
                            "missing writer claim cancellation",
                        ))
                    }
                });
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
    fn promote_writer_claims(
        &mut self,
        claim: sto_core::protocol::write_reservations::Claim,
    ) -> Result<sto_core::protocol::write_reservations::Admission> {
        use sto_core::protocol::write_reservations::{Acquisition, Admission};
        let owners = self.read_view.clone().ok_or_else(|| {
            Error::new(
                ErrorCode::Invalid,
                "writer promotion requires its original captured owners",
            )
        })?;
        if owners != self.remotes.owners() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "writer promotion owner set changed",
            ));
        }
        let mut promoted = Vec::new();
        for owner in owners {
            let Value::WriterClaim(result) = self.remotes.call(
                owner,
                Action::PromoteWriter {
                    owner,
                    claim: claim.clone(),
                },
            )?
            else {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing writer promotion result",
                ));
            };
            match result {
                Acquisition::Granted(id) => {
                    if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                        return Err(Error::new(
                            ErrorCode::Transport,
                            "invalid writer promotion identity",
                        ));
                    }
                    promoted.push(id);
                }
                Acquisition::Conflict | Acquisition::Capacity => {
                    self.revert_writer_promotions(&promoted)?;
                    return Ok(if result == Acquisition::Conflict {
                        Admission::WriterBusy
                    } else {
                        Admission::Capacity
                    });
                }
            }
        }
        for &id in &promoted {
            if self
                .remotes
                .call(id.owner, Action::ConfirmWriterPromotion { id })?
                != Value::Done
            {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing writer promotion confirmation",
                ));
            }
        }
        self.writer_claim = Some(claim);
        Ok(Admission::Admitted)
    }
    fn revert_writer_promotions(
        &mut self,
        promoted: &[sto_core::protocol::write_reservations::Id],
    ) -> Result<()> {
        let mut failure = None;
        for &id in promoted {
            let result = self
                .remotes
                .call(id.owner, Action::RevertWriterPromotion { id })
                .and_then(|reply| {
                    if reply == Value::Done {
                        Ok(())
                    } else {
                        Err(Error::new(
                            ErrorCode::Transport,
                            "missing writer promotion reversal",
                        ))
                    }
                });
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
    /// Keep the original participants alive. Failure poisons this attempt; it
    /// never selects fresh endpoints or reconstructs a newer snapshot.
    pub fn heartbeat(&mut self) -> Result<()> {
        self.attempt(|this| {
            this.remotes.heartbeat()?;
            this.last_read_view_heartbeat = Instant::now();
            Ok(())
        })
    }
    fn maintain_read_view(&mut self) -> Result<()> {
        // Foreground traffic to one owner must not starve the other captured
        // owners. Idle callers still schedule heartbeat through their owner lane.
        if self.read_view.is_some()
            && self.last_read_view_heartbeat.elapsed() >= Duration::from_secs(5)
        {
            self.heartbeat()?;
        }
        Ok(())
    }
    fn access_owner(&mut self, owner: u32) -> Result<()> {
        if self
            .read_view
            .as_ref()
            .is_some_and(|owners| owners.binary_search(&owner).is_err())
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "owner is outside the captured read view",
            ));
        }
        self.maintain_read_view()?;
        self.accessed = true;
        Ok(())
    }

    fn routed_target(
        &self,
        schema: &crate::migration::Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Target> {
        let mut target = schema.target(table, key, self.store.owner, false)?;
        let spec = schema.spec(table.table)?;
        if self.store.migration && spec.kind == crate::migration::Kind::Governed {
            let warehouse = table.warehouse.to_be_bytes();
            let coordinate = if spec.warehouse {
                warehouse.as_slice()
            } else {
                key
            };
            let route = self
                .protection
                .as_ref()
                .expect("transaction epoch")
                .captured_route(table.table, coordinate)?;
            target.owner = route.owner;
            target.access.route = Some(route);
        }
        Ok(target)
    }

    /// Restrict this attempt to historical reads and rollback cleanup.
    pub fn set_read_snapshot(&mut self, snapshot: ReadSnapshot) -> Result<()> {
        if self.writes
            || self.read_view_requested
            || self.accessed
            || !snapshot.timestamp.is_valid()
            || self.read_snapshot.is_some_and(|old| old != snapshot)
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot cannot join a read/write attempt",
            ));
        }
        if self
            .protection
            .as_ref()
            .expect("transaction epoch")
            .routing_version()
            != snapshot.routing_version
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "snapshot routing generation changed; create a new snapshot",
            ));
        }
        self.read_snapshot = Some(snapshot);
        Ok(())
    }
    /// Point access uses the same captured routing epoch as routed scans.
    pub fn get_routed(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.attempt(|this| {
            let target = this.routed_target(schema, table, key)?;
            this.get(&target, key)
        })
    }
    pub fn mutate_routed(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        let target = self.attempt(|this| this.routed_target(schema, table, key))?;
        self.mutate(&target, mutation, key, value)
    }

    /// Scan all captured routing segments in key order. The existing checked
    /// cursor/page core bounds each RPC and verifies order, EOF and snapshot
    /// provenance before rows are delivered. Limit applies across all segments.
    pub fn scan_routed(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.scan_routed_with(schema, table, lower, upper, reverse, (limit, false))
    }
    /// Read one bounded page. An empty result certifies EOF across all captured
    /// routing segments; continuation uses the last returned binary key.
    pub fn scan_routed_page(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        if self.read_snapshot.is_none() && self.read_view.is_none() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "paged scans require a historical snapshot or certified read view",
            ));
        }
        self.scan_routed_with(schema, table, lower, upper, reverse, (64, true))
    }
    fn scan_routed_with(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: (usize, bool),
    ) -> Result<Vec<Row>> {
        let (limit, single_page) = limit;
        self.attempt(|this| {
            if this.read_scopes.as_ref().is_some_and(|scopes| table.warehouse != 0 || !scopes.contains_range(table.table, &lower, &upper)) {
                return Err(Error::new(ErrorCode::Invalid, "routed scan exceeds captured SQL scopes"));
            }
            if limit == 0 {
                return Ok(Vec::new());
            }
            let (lower, upper) = crate::scan::bounds(lower, upper);
            if upper.as_ref().is_some_and(|upper| lower >= *upper) {
                return Ok(Vec::new());
            }
            let log_id = schema.log_id(table)?;
            let spec = schema.spec(table.table)?;
            let governed = this.store.migration && spec.kind == crate::migration::Kind::Governed;
            let mut rows = Vec::new();
            if governed && !spec.warehouse {
                let segments = this
                    .protection
                    .as_ref()
                    .expect("transaction epoch")
                    .segments(table.table, &lower, upper.as_deref(), reverse)?;
                for segment in segments {
                    let target = Target {
                        owner: segment.route.owner,
                        access: Access {
                            table,
                            route: Some(segment.route),
                        },
                        log_id,
                    };
                    this.scan_pages(
                        &target,
                        segment.lower,
                        segment.upper,
                        reverse,
                        &mut rows,
                        (limit, single_page),
                    )?;
                    if rows.len() == limit || (single_page && !rows.is_empty()) {
                        break;
                    }
                }
            } else {
                let mut target = schema.target(table, &lower, this.store.owner, false)?;
                if governed {
                    let route = this
                        .protection
                        .as_ref()
                        .expect("transaction epoch")
                        .captured_route(table.table, &table.warehouse.to_be_bytes())?;
                    target.owner = route.owner;
                    target.access.route = Some(route);
                }
                this.scan_pages(
                    &target,
                    lower,
                    upper,
                    reverse,
                    &mut rows,
                    (limit, single_page),
                )?;
            }
            Ok(rows)
        })
    }
    fn scan_pages(
        &mut self,
        target: &Target,
        lower: Vec<u8>,
        upper: Option<Vec<u8>>,
        reverse: bool,
        rows: &mut Vec<Row>,
        limit: (usize, bool),
    ) -> Result<()> {
        self.access_owner(target.owner)?;
        let (limit, single_page) = limit;
        let identity = self.remotes.remote_identity(target.owner)?;
        let mut driver = crate::scan::Driver::new(target, identity, lower, upper, reverse)?;
        loop {
            // A single routed scan can spend longer than the lease idle period
            // on one owner. Retain all views between its bounded RPC pages.
            self.maintain_read_view()?;
            let request = driver.request()?;
            let response = self.remotes.call(
                target.owner,
                match self.read_snapshot {
                    Some(snapshot) => Action::SnapshotScanPage {
                        access: target.access.clone(),
                        request,
                        timestamp: snapshot.timestamp,
                    },
                    None => Action::ScanPage {
                        access: target.access.clone(),
                        request,
                    },
                },
            )?;
            let Value::Page { bytes, .. } = response else {
                return Err(Error::new(ErrorCode::Transport, "missing scan page"));
            };
            if driver.consume(&bytes, rows, limit)? || (single_page && !rows.is_empty()) {
                return Ok(());
            }
        }
    }

    fn attempt<T>(&mut self, operation: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let result = self
            .protection
            .as_ref()
            .expect("transaction epoch")
            .check()
            .and_then(|()| operation(self));
        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }
        result
    }
    pub fn id(&self) -> journal::TransactionId {
        self.remotes.transaction_id()
    }
    pub(crate) fn gateway_receipt(&mut self, receipt: GatewayReceipt) {
        self.receipt = Some(receipt);
    }
    pub fn get(&mut self, target: &Target, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.attempt(|this| {
            this.access_owner(target.owner)?;
            if key.len() > MAX_KEY {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "key exceeds protocol limit",
                ));
            }
            match this.remotes.call(
                target.owner,
                match this.read_snapshot {
                    Some(snapshot) => Action::SnapshotGet {
                        access: target.access.clone(),
                        key: key.to_vec(),
                        timestamp: snapshot.timestamp,
                    },
                    None => Action::Get {
                        access: target.access.clone(),
                        key: key.to_vec(),
                    },
                },
            )? {
                Value::Point { value, .. } => Ok(value),
                _ => Err(Error::new(
                    ErrorCode::Transport,
                    "missing participant read result",
                )),
            }
        })
    }
    pub fn mutate(
        &mut self,
        target: &Target,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        if self.read_snapshot.is_some() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot attempt is read-only",
            ));
        }
        // Refusing a stale upgrade leaves the read-only view usable, matching
        // SQLite's BUSY_SNAPSHOT lifecycle. Do this before staging any effect.
        if self.read_view.is_some() && !self.writes && !self.admit_write()? {
            return Err(Error::new(
                ErrorCode::Busy,
                "retained snapshot cannot upgrade to a writer",
            ));
        }
        self.attempt(|this| {
            this.access_owner(target.owner)?;
            if key.len() > MAX_KEY || value.len() > MAX_VALUE {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "mutation exceeds protocol limits",
                ));
            }
            this.remotes.bind_target(target, key)?;
            this.remotes
                .stage(target.owner, target.log_id, mutation, key, value)?;
            this.writes = true;
            Ok(())
        })
    }

    pub fn scan(
        &mut self,
        target: &Target,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        if self.read_snapshot.is_some() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot scans require routed paging",
            ));
        }
        self.attempt(|this| {
            this.access_owner(target.owner)?;
            let action = Action::Scan {
                access: target.access.clone(),
                lower,
                upper,
                reverse,
                limit,
            };
            if !action.valid() {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "invalid scan bounds or row limit",
                ));
            }
            match this.remotes.call(target.owner, action)? {
                Value::Scan { rows, .. } => Ok(rows),
                _ => Err(Error::new(
                    ErrorCode::Transport,
                    "missing participant scan result",
                )),
            }
        })
    }
    pub fn commit(mut self) -> Result<()> {
        if self.read_snapshot.is_some() {
            self.abort()?;
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot attempts finish with rollback, not commit",
            ));
        }
        if let Err(error) = self.protection.as_ref().expect("transaction epoch").check() {
            self.failed.get_or_insert(error);
        }
        if let Some(error) = self.failed.take() {
            self.abort_inner()?;
            return Err(error);
        }
        self.finished = true;
        let owners = self.remotes.owners();
        let mut effects = NativeEffects {
            remotes: &mut self.remotes,
            store: &self.store,
            owners,
            proposal: MakoTimestamp::ZERO,
            durable: None,
            receipt: self.receipt.take(),
            registered: false,
            registration: None,
            read_only_view: self.read_view.is_some() && !self.writes,
        };
        let completion = commit::coordinate(&mut effects);
        let acknowledged = completion.as_ref().ok().filter(|c| c.acknowledged).map(|c| c.outcome);
        let mut result = match completion {
            Ok(completion) if completion.outcome == Outcome::Commit && completion.acknowledged => {
                Ok(())
            }
            Ok(completion) if completion.outcome == Outcome::Abort && completion.acknowledged => {
                Err(completion
                    .failure
                    .filter(|error| {
                        matches!(
                            error.code,
                            ErrorCode::Conflict
                                | ErrorCode::RouteChanged
                                | ErrorCode::Busy
                                | ErrorCode::Capacity
                        )
                    })
                    .unwrap_or_else(|| {
                        Error::new(ErrorCode::Conflict, "transaction aborted by coordinator")
                    }))
            }
            Ok(completion) => Err(Error::new(
                ErrorCode::Unknown,
                format!(
                    "transaction {:?} has saved {:?}; completion is pending: {:?}",
                    completion.transaction.id, completion.outcome, completion.delivery_failure
                ),
            )),
            Err(error) => Err(error),
        };
        if matches!(&result, Err(error) if !matches!(error.code, ErrorCode::Conflict | ErrorCode::RouteChanged | ErrorCode::Busy | ErrorCode::Capacity | ErrorCode::Invalid))
        {
            let registered = effects.registered;
            let registration = effects.registration.take();
            // No Prepare can have been sent if registration did not return.
            // Keep its exact descriptor if its acknowledgement was lost.
            if !registered && self.read_view_requested
                && self.cancel_unprepared(registration).is_ok()
            {
                return Err(Error::new(ErrorCode::Conflict, "unprepared transaction was durably aborted"));
            }
            *self.client_fenced = true;
            self.retain_snapshot = !registered;
            if !registered {
                result = result.map_err(|error| Error::new(ErrorCode::Unknown, error.to_string()));
            }
        }
        if let Some(view) = &self.exported_read_view {
            if let Some(outcome) = acknowledged {
                if let Err(error) = view.activate(outcome) {
                    if result.is_ok() {
                        // The write is known committed. Losing the reader must
                        // not fence the transaction as Unknown or invite retry.
                        return Err(Error::new(ErrorCode::CommittedFailure,
                            format!("transaction committed but its read view failed: {error}")));
                    }
                }
            } else {
                view.abandon_pending();
            }
        }
        if let Some(connection) = &self.exported_connection {
            if let Some(outcome) = acknowledged {
                if let Err(error) = connection.activate(outcome) {
                    if result.is_ok() {
                        return Err(Error::new(ErrorCode::CommittedFailure,
                            format!("transaction committed but its connection lease failed: {error}")));
                    }
                }
            } else { connection.abandon_pending(); }
        }
        result
    }
    pub fn abort(mut self) -> Result<()> {
        self.abort_inner()
    }
    fn abort_inner(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        let result = self.remotes.abort();
        let result = if result.is_err() && self.read_view_requested {
            self.cancel_unprepared(None)
        } else {
            result
        };
        let result = result.map_err(|error| {
            *self.client_fenced = true;
            self.retain_snapshot = true;
            Error::new(
                ErrorCode::Unknown,
                format!("transaction cleanup was not confirmed: {error}"),
            )
        });
        if let Some(view) = &self.exported_read_view {
            if result.is_ok() {
                // Cleanup is known; a failed reader cannot make it uncertain.
                if let Err(error) = view.activate(Outcome::Abort) {
                    return Err(Error::new(ErrorCode::Closed,
                        format!("transaction aborted but its read view failed: {error}")));
                }
            } else {
                view.abandon_pending();
            }
        }
        if let Some(connection) = &self.exported_connection {
            if result.is_ok() {
                if let Err(error) = connection.activate(Outcome::Abort) {
                    return Err(Error::new(ErrorCode::Closed,
                        format!("transaction aborted but its connection lease failed: {error}")));
                }
            } else { connection.abandon_pending(); }
        }
        result
    }

    /// This path is reachable only before any Prepare was sent. Ordinary Abort
    /// can lose an old lease after restart. A saved Abort lets every original
    /// authority confirm cleanup without opening a replacement read view.
    fn cancel_unprepared(&mut self, registration: Option<journal::Transaction>) -> Result<()> {
        use sto_core::clock::distributed::{CommitTime, DistributedTerm};
        let transaction = if let Some(transaction) = registration {
            transaction
        } else {
            let term = DistributedTerm::new(self.remotes.identity().term)
                .map_err(|error| Error::new(ErrorCode::Invalid, error.to_string()))?;
            journal::Transaction {
                version: journal::VERSION,
                id: self.remotes.transaction_id(),
                // Abort publishes no rows and needs no commit timestamp. This
                // valid descriptor is never used to send Lock or Prepare.
                commit_time: CommitTime::new(MakoTimestamp::new(0, 0, 1).unwrap(), term),
                durable: self.store.journal.durable(),
                members: self.remotes.members(),
            }
        };
        transaction.validate()?;
        self.store.journal.apply(&Record::Begin(transaction.clone()))?;
        if crate::prepared::local_decision(&self.store, &transaction, true)? != Some(Outcome::Abort) {
            return Err(Error::new(ErrorCode::Unknown, "cancellation has no saved Abort"));
        }
        match resolve_transaction(self.network.clone(), self.store.clone(), transaction.id, self.timeout)? {
            Outcome::Abort => Ok(()),
            Outcome::Commit => Err(Error::new(ErrorCode::Unknown, "cancellation resolved as Commit")),
        }
    }
}
impl Drop for Transaction<'_, '_> {
    fn drop(&mut self) {
        if let Some(view) = &self.exported_read_view { view.abandon_pending(); }
        if let Some(connection) = &self.exported_connection { connection.abandon_pending(); }
        let _ = self.abort_inner();
        if self.retain_snapshot {
            if let Some(protection) = self.protection.take() {
                self.store.quarantine_transaction(self.remotes.transaction_id(), protection);
            }
        }
    }
}

struct NativeEffects<'a> {
    remotes: &'a mut Remotes,
    store: &'a Store,
    owners: Vec<u32>,
    proposal: MakoTimestamp,
    durable: Option<bool>,
    receipt: Option<GatewayReceipt>,
    registered: bool,
    registration: Option<journal::Transaction>,
    read_only_view: bool,
}
impl Effects for NativeEffects<'_> {
    fn participants(&self) -> usize {
        self.owners.len()
    }
    fn lock(&mut self, member: usize) -> Result<()> {
        match self.remotes.transaction_call(
            self.owners[member],
            if self.read_only_view {
                TransactionAction::LockReadView
            } else {
                TransactionAction::Lock
            },
        )? {
            TransactionValue::Locked { timestamp, durable } => {
                if !timestamp.is_valid() {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "invalid participant HLC proposal",
                    ));
                }
                if self.durable.is_some_and(|expected| expected != durable) {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "transaction mixes durable and volatile participants",
                    ));
                }
                self.durable = Some(durable);
                self.proposal = self.proposal.max(timestamp);
                Ok(())
            }
            _ => Err(Error::new(
                ErrorCode::Transport,
                "missing participant lock acknowledgement",
            )),
        }
    }

    fn register(&mut self) -> Result<journal::Transaction> {
        use sto_core::clock::distributed::{CommitTime, DistributedTerm};
        let origin = self
            .store
            .owner
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "timestamp origin exhausted"))?;
        let timestamp = self
            .proposal
            .with_origin(origin)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid timestamp origin"))?;
        let term = DistributedTerm::new(self.remotes.identity().term)
            .map_err(|error| Error::new(ErrorCode::Invalid, error.to_string()))?;
        let transaction = journal::Transaction {
            version: journal::VERSION,
            id: self.remotes.transaction_id(),
            commit_time: CommitTime::new(timestamp, term),
            durable: self.durable.expect("locked membership"),
            members: self.remotes.members(),
        };
        transaction.validate()?;
        self.registration = Some(transaction.clone());
        self.store
            .journal
            .apply(&Record::Begin(transaction.clone()))?;
        #[cfg(feature = "test-hooks")]
        registration_reply::after(transaction.id)?;
        self.registered = true;
        Ok(transaction)
    }
    fn prepare(&mut self, member: usize, transaction: &journal::Transaction) -> Result<()> {
        let action = if let Some(receipt) = &self.receipt {
            TransactionAction::PrepareGateway {
                transaction: transaction.clone(),
                receipt: receipt.clone(),
            }
        } else {
            TransactionAction::Prepare(transaction.clone())
        };
        match self.remotes.transaction_call(self.owners[member], action)? {
            TransactionValue::Prepared => Ok(()),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "missing participant Yes vote",
            )),
        }
    }
    fn decide(&mut self, transaction: &journal::Transaction, proposed: Outcome) -> Result<Outcome> {
        match self.store.journal.apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome: proposed,
        }) {
            Ok(entry) => entry
                .decision
                .ok_or_else(|| Error::new(ErrorCode::Unknown, "decision was not saved")),
            Err(error) => self
                .store
                .journal
                .lookup(transaction.id)?
                .and_then(|entry| entry.decision)
                .ok_or(error),
        }
    }
    fn complete(
        &mut self,
        member: usize,
        transaction: &journal::Transaction,
        outcome: Outcome,
    ) -> Result<()> {
        match self.remotes.transaction_call(
            self.owners[member],
            TransactionAction::Decide {
                transaction: transaction.clone(),
                outcome,
            },
        )? {
            TransactionValue::Completed(saved) if saved == outcome => {
                #[cfg(feature = "test-hooks")]
                completion_pause::after(transaction.id, self.owners[member], outcome)?;
                Ok(())
            }
            _ => Err(Error::new(
                ErrorCode::Unknown,
                "missing participant completion acknowledgement",
            )),
        }
    }
    fn abort_unprepared(&mut self, member: usize) -> Result<()> {
        self.remotes
            .call(self.owners[member], Action::Abort)
            .map(|_| ())
    }
}


/// Drop a saved registration's acknowledgement for one exact attempt.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub mod registration_reply {
    use super::{journal::TransactionId, Error, ErrorCode, Result};
    use std::sync::Mutex;

    static LOST: Mutex<Option<TransactionId>> = Mutex::new(None);
    pub struct Guard(TransactionId);
    pub fn lose_once(id: TransactionId) -> Result<Guard> {
        let mut lost = LOST.lock().expect("registration reply injection");
        if lost.is_some() {
            return Err(Error::new(ErrorCode::Busy, "registration reply injection occupied"));
        }
        *lost = Some(id);
        Ok(Guard(id))
    }
    pub(super) fn after(id: TransactionId) -> Result<()> {
        let mut lost = LOST.lock().expect("registration reply injection");
        if *lost == Some(id) {
            lost.take();
            return Err(Error::new(ErrorCode::Transport, "injected lost registration acknowledgement"));
        }
        Ok(())
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            let mut lost = LOST.lock().expect("registration reply injection");
            if *lost == Some(self.0) {
                lost.take();
            }
        }
    }
}

/// Controlled native completion schedules. Absent from production builds.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub mod completion_pause {
    use super::{journal::TransactionId, Error, ErrorCode, Outcome, Result};
    use std::{
        sync::{mpsc, Mutex},
        time::Duration,
    };

    struct Hook {
        id: TransactionId,
        owner: u32,
        reached: mpsc::SyncSender<()>,
        release: mpsc::Receiver<()>,
    }
    static HOOK: Mutex<Option<Hook>> = Mutex::new(None);

    pub struct Pause {
        id: TransactionId,
        owner: u32,
        reached: mpsc::Receiver<()>,
        release: mpsc::SyncSender<()>,
    }
    /// Pause this exact attempt after the owner's saved Commit is installed and
    /// acknowledged. Other participants have prepared, but need not be complete.
    pub fn arm(id: TransactionId, owner: u32) -> Result<Pause> {
        let mut slot = HOOK.lock().expect("completion test hook");
        if slot.is_some() {
            return Err(Error::new(
                ErrorCode::Busy,
                "completion test hook already armed",
            ));
        }
        let (reached_tx, reached_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        *slot = Some(Hook {
            id,
            owner,
            reached: reached_tx,
            release: release_rx,
        });
        Ok(Pause {
            id,
            owner,
            reached: reached_rx,
            release: release_tx,
        })
    }
    impl Pause {
        pub fn wait(&self, timeout: Duration) -> Result<()> {
            self.reached
                .recv_timeout(timeout)
                .map_err(|e| Error::new(ErrorCode::Transport, format!("completion pause: {e}")))
        }
        pub fn resume(self) {
            drop(self);
        }
    }
    impl Drop for Pause {
        fn drop(&mut self) {
            let mut slot = HOOK.lock().expect("completion test hook");
            if slot
                .as_ref()
                .is_some_and(|hook| hook.id == self.id && hook.owner == self.owner)
            {
                slot.take();
            }
            // Also release on test unwind, before the scope joins its writer.
            let _ = self.release.try_send(());
        }
    }
    pub(super) fn after(id: TransactionId, owner: u32, outcome: Outcome) -> Result<()> {
        if outcome != Outcome::Commit {
            return Ok(());
        }
        let hook = {
            let mut slot = HOOK.lock().expect("completion test hook");
            if slot
                .as_ref()
                .is_some_and(|hook| hook.id == id && hook.owner == owner)
            {
                slot.take()
            } else {
                None
            }
        };
        if let Some(hook) = hook {
            if hook.reached.send(()).is_err() {
                return Ok(());
            }
            hook.release
                .recv_timeout(Duration::from_secs(20))
                .map_err(|e| {
                    Error::new(ErrorCode::Unknown, format!("completion pause expired: {e}"))
                })?;
        }
        Ok(())
    }
}
