//! Distributed OCC coordinator over service-owned participants.
use crate::{
    gateway_protocol::read_error,
    rpc::Network,
    storage::{Protection, Store},
    wire::*,
};
use mako_storage_api as sto;
use std::{
    collections::BTreeMap,
    io::Read,
    sync::Arc,
    time::{Duration, Instant},
};
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::{
    commit::{self, Effects, ReadEffects},
    journal::{self, Outcome, Record},
    remote::Remotes,
};

pub use crate::wire::Target;
mod session;
pub use session::ClientSession;

enum Standalone {
    Scan(Instant),
    Point(Instant),
}

pub struct Client {
    network: Arc<Network>,
    endpoints: Arc<BTreeMap<u32, String>>,
    replicas: BTreeMap<u32, ReplicaSet>,
    stream: Stream,
    incarnation: u64,
    attempt: u64,
    token: sto_core::protocol::sessions::Token,
    term: u32,
    timeout: Duration,
    fenced: bool,
    // A new leader cannot infer this from an absent registration. Remember
    // the kind of the last attempt, never its value or outcome.
    last_read: bool,
    allocation: session::Allocation,
}
impl Client {
    pub fn new(
        network: Arc<Network>,
        mut endpoints: BTreeMap<u32, String>,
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
        crate::configuration::normalize_peers(&mut endpoints)?;
        let mut nonce = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut nonce))
            .map_err(|e| Error::new(ErrorCode::Fatal, format!("client incarnation: {e}")))?;
        let incarnation = (u64::from_ne_bytes(nonce) & (u64::MAX >> 1)).max(1);
        Ok(Self {
            network,
            endpoints: Arc::new(endpoints),
            replicas: BTreeMap::new(),
            stream,
            incarnation,
            attempt: 0,
            token: Default::default(),
            term,
            timeout,
            fenced: false,
            last_read: false,
            allocation: session::Allocation::Local(ClientSession::default()),
        })
    }
    /// Identity of the last begin attempt, including an uncertain begin failure.
    pub fn last_attempt_id(&self) -> journal::TransactionId {
        journal::TransactionId {
            coordinator: self.stream.node,
            worker: self.stream.worker,
            incarnation: self.incarnation,
            attempt: self.attempt,
            token: self.token,
        }
    }
    pub fn is_fenced(&self) -> bool {
        self.fenced
    }

    fn check_fence(&self) -> Result<()> {
        if self.fenced {
            return Err(Error::new(
                ErrorCode::Unknown,
                "client has an unresolved outcome or remote cleanup",
            ));
        }
        Ok(())
    }
    pub fn set_replicas(&mut self, owner: u32, mut replicas: ReplicaSet) -> Result<()> {
        replicas.normalize()?;
        self.replicas.insert(owner, replicas);
        Ok(())
    }
    /// Resolve the saved attempt without executing its body again. An available
    /// authority can choose Abort only while Pending; a saved Commit is
    /// completed at every participant. A missing write registration can be
    /// sealed as Abort for a session. An unsaved read must be repeated.
    pub fn resolve(&mut self, store: Arc<Store>, id: journal::TransactionId) -> Result<Outcome> {
        if id.coordinator != store.owner || id != self.last_attempt_id() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "transaction does not identify this client's last attempt",
            ));
        }
        if self.last_read {
            self.check_read_fence()?;
            // Preserve the session refusals, but never seal a read. Even
            // after failover a status question must not create a decision.
            if let Some(sessions) = store
                .log
                .sessions()
                .filter(|_| sto_core::protocol::sessions::numbered(id.incarnation))
            {
                sessions.never_began(id, false).map_err(read_error)?;
            }
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read not saved, try again",
            ));
        }
        let outcome =
            resolve_issued(self.network.clone(), store, id, self.timeout).inspect_err(|e| {
                if e.code == ErrorCode::SessionExpired {
                    if let session::Allocation::Local(session) = &self.allocation {
                        session.expired(id);
                    }
                    self.fenced = false;
                }
            })?;
        if let session::Allocation::Local(session) = &self.allocation {
            session.acknowledge(id);
        }
        self.fenced = false;
        Ok(outcome)
    }
    pub fn begin<'a, 'worker>(
        &'a mut self,
        store: Arc<Store>,
        worker: &'worker mut sto::Worker,
    ) -> Result<Transaction<'a, 'worker>> {
        self.begin_inner(store, worker, None, None)
    }

    /// Start an attempt known to be read-only. The first participant
    /// message can bind the lease instead of opening a write transaction.
    pub fn begin_snapshot<'a, 'worker>(
        &'a mut self,
        store: Arc<Store>,
        worker: &'worker mut sto::Worker,
        lease: Arc<crate::history::SnapshotLease>,
    ) -> Result<Transaction<'a, 'worker>> {
        self.begin_inner(store, worker, Some(lease), None)
    }

    /// A fresh embedded lane can certify a batch of current point reads
    /// without opening a session or promising an outcome by ID. The caller
    /// owns retries and supplies the original deadline on every attempt.
    pub fn begin_read_until<'a, 'worker>(
        &'a mut self,
        store: Arc<Store>,
        worker: &'worker mut sto::Worker,
        deadline: Instant,
    ) -> Result<Transaction<'a, 'worker>> {
        if self.attempt != 0 || !matches!(self.allocation, session::Allocation::Local(_)) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "read needs a fresh local client",
            ));
        }
        self.begin_inner(store, worker, None, Some(Standalone::Point(deadline)))
    }

    fn begin_inner<'a, 'worker>(
        &'a mut self,
        store: Arc<Store>,
        worker: &'worker mut sto::Worker,
        lease: Option<Arc<crate::history::SnapshotLease>>,
        standalone: Option<Standalone>,
    ) -> Result<Transaction<'a, 'worker>> {
        self.check_fence()?;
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
        let plain = matches!(standalone, Some(Standalone::Point(_)));
        let read_deadline = standalone.map(|read| match read {
            Standalone::Scan(end) | Standalone::Point(end) => end,
        });
        let timeout = if read_deadline.is_some() {
            (self.timeout / 2).max(Duration::from_nanos(1))
        } else {
            self.timeout
        };
        let protection = match read_deadline {
            Some(end) => store.protect_coordinator_until(end.min(Instant::now() + timeout))?,
            None => store.protect_coordinator()?,
        };
        let service = crate::receiver::ParticipantService::for_store(&store, self.network.clone())?;
        let endpoint = service.endpoint(&store)?;
        let transport = Arc::new(crate::receiver::LocalTransport {
            service,
            network: self.network.clone(),
            endpoint: endpoint.clone(),
            owner: store.owner,
            deadline: read_deadline,
            plain,
        });
        let registry = store.membership.get().map(|m| m.snapshot());
        let mut endpoints = registry
            .as_ref()
            .map_or_else(|| (*self.endpoints).clone(), |r| r.endpoints());
        let replicas = registry
            .as_ref()
            .map_or_else(|| self.replicas.clone(), |r| r.replicas());
        // Freeze the committed directory for this transaction. Later changes
        // must not rewrite a saved participant descriptor during resolution.
        #[cfg(feature = "logging")]
        let replicas = if registry.is_none()
            && (store.raft.get().is_some() || replicas.contains_key(&store.owner))
        {
            let mut replicas = replicas;
            if let Some(live) = crate::replication::local_replicas(&store)
                .filter(|r| r.endpoints.contains(&endpoint))
            {
                replicas.insert(store.owner, live);
            }
            replicas
        } else {
            replicas
        };
        endpoints.insert(store.owner, endpoint);
        let ticket = self.take_number(&store, &protection, read_deadline.filter(|_| plain))?;
        self.last_read = read_deadline.is_some();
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
            timeout,
        )
        .with_token(self.token);
        // Logged stores start historical participants with SnapshotBegin.
        if lease.is_none() || !store.logged_history() {
            if let Err(error) = remotes.call(store.owner, Action::Begin) {
                if remotes.abort().is_err() {
                    self.fenced = true;
                }
                if let Some(ticket) = ticket {
                    ticket.finish(!self.fenced, false);
                }
                return Err(error);
            }
        }
        let mut attempt = Transaction {
            worker: std::marker::PhantomData,
            finished: false,
            remotes,
            store,
            protection: Some(protection),
            client_fenced: &mut self.fenced,
            client_last_read: &mut self.last_read,
            ticket,
            failed: None,
            receipt: None,
            handoff: matches!(self.allocation, session::Allocation::Handoff(_)),
            plain,
            retain_snapshot: false,
            read_snapshot: None,
            wrote: false,
        };
        if let Some(snapshot) = lease {
            if let Err(error) = attempt.set_read_snapshot(snapshot) {
                attempt.abort()?;
                return Err(error);
            }
        }
        Ok(attempt)
    }

    fn check_read_fence(&self) -> Result<()> {
        if self.fenced && self.last_read {
            return Err(Error::new(
                ErrorCode::Transport,
                "read cleanup unconfirmed, try again on a new stream",
            ));
        }
        // A previously unresolved write still needs its original resolution.
        self.check_fence()
    }

    /// A standalone scan may restart from the original bounds on transport
    /// loss. Transaction::scan never retries part of a larger body.
    pub fn scan(
        &mut self,
        store: Arc<Store>,
        worker: &mut sto::Worker,
        target: &Target,
        bounds: (Bound, Bound),
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.check_read_fence()?;
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "scan deadline overflow"))?;
        let mut delay = Duration::from_millis(1);
        loop {
            if Instant::now() >= deadline {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    "scan timed out, try again",
                ));
            }
            let result = self
                .begin_inner(
                    store.clone(),
                    worker,
                    None,
                    Some(Standalone::Scan(deadline)),
                )
                .and_then(|mut tx| {
                    let rows =
                        tx.scan(target, bounds.0.clone(), bounds.1.clone(), reverse, limit)?;
                    tx.commit()?;
                    Ok(rows)
                });
            let Err(error) = result else { return result };
            self.check_read_fence()?;
            let error = read_error(error);
            if !matches!(error.code, ErrorCode::RouteChanged | ErrorCode::Busy)
                || deadline.saturating_duration_since(Instant::now()) <= delay
            {
                return Err(error);
            }
            std::thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_millis(25));
        }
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
                let interrupted_read = transaction.failed.is_some()
                    && transaction.read_snapshot.is_none()
                    && transaction.read_only();
                Err(after_abort(error, interrupted_read, transaction.abort()))
            }
        }
    }
}

// A repeatable body still needs a usable stream. A failed release takes
// precedence over the original error, even on a read that published nothing.
fn after_abort(error: Error, read: bool, cleanup: Result<()>) -> Error {
    match (read, cleanup) {
        (true, Ok(())) => read_error(error),
        (true, Err(failure)) => read_cleanup_error(failure),
        (false, result) => result.err().unwrap_or(error),
    }
}

fn read_cleanup_error(error: Error) -> Error {
    Error::new(
        ErrorCode::Transport,
        format!(
            "read cleanup unconfirmed ({}), try again on a new stream",
            error.message
        ),
    )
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
    resolve(network, store, id, timeout, false)
}

/// Like `resolve_transaction`, for a caller which knows that a recoverable
/// transaction took this number and its body has ended. A missing registration
/// is closed through the log. Never use this to look up a quiet read.
pub fn resolve_issued(
    network: Arc<Network>,
    store: Arc<Store>,
    id: journal::TransactionId,
    timeout: Duration,
) -> Result<Outcome> {
    resolve(network, store, id, timeout, true)
}

fn resolve(
    network: Arc<Network>,
    store: Arc<Store>,
    id: journal::TransactionId,
    timeout: Duration,
    issued: bool,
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
    let sessions = store
        .log
        .sessions()
        .filter(|_| sto_core::protocol::sessions::numbered(id.incarnation));
    let mut registration = None;
    if let Some(sessions) = sessions {
        if sessions.never_began(id, false)? {
            return Ok(Outcome::Abort);
        }
        registration = store.journal.lookup(id)?;
        if registration.is_none() && issued && sessions.never_began(id, true)? {
            return Ok(Outcome::Abort);
        }
    }
    // Without the seal, a delayed Begin has won the race.
    if registration.is_none() {
        registration = store.journal.lookup(id)?;
    }
    let transaction = registration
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
        deadline: None,
        plain: false,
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
        if matches!(
            error.code,
            ErrorCode::OldNumber | ErrorCode::SessionExpired | ErrorCode::SessionBusy
        ) {
            return Err(error);
        }
        if let Some(membership) = store.membership.get() {
            let _ = membership.refresh(&store);
        }
        return Err(Error::new(
            ErrorCode::Unknown,
            format!("saved {outcome:?}; completion pending: {error}"),
        ));
    }
    Ok(outcome)
}

pub struct Transaction<'client, 'worker> {
    worker: std::marker::PhantomData<&'worker mut sto::Worker>,
    finished: bool,
    remotes: Remotes,
    store: Arc<Store>,
    protection: Option<Protection>,
    client_fenced: &'client mut bool,
    client_last_read: &'client mut bool,
    ticket: Option<session::Ticket>,
    // A failed operation cannot be ignored to publish a partial transaction.
    failed: Option<Error>,
    receipt: Option<GatewayReceipt>,
    // An outer API can promise resolution by ID even for an empty write set.
    handoff: bool,
    plain: bool,
    retain_snapshot: bool,
    read_snapshot: Option<Arc<crate::history::SnapshotLease>>,
    wrote: bool,
}
impl Transaction<'_, '_> {
    /// The immutable log authority retained for this attempt, independent of
    /// the client stream term and of later replica-status observations.
    pub fn authority(&self) -> Option<u64> {
        self.protection.as_ref().expect("transaction epoch").authority()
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

    /// Bind this attempt to the original lease. A copied HLC alone cannot
    /// authenticate the database, lifetime or authority of a snapshot.
    pub fn set_read_snapshot(
        &mut self,
        snapshot: Arc<crate::history::SnapshotLease>,
    ) -> Result<()> {
        if self.plain
            || !snapshot.belongs_to(&self.store)
            || !sto_core::protocol::verified::admission::historical_attempt(
                self.wrote,
                snapshot.timestamp.is_valid(),
                self.read_snapshot
                    .as_ref()
                    .is_none_or(|old| Arc::ptr_eq(old, &snapshot)),
            )
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "snapshot cannot join a read/write attempt",
            ));
        }
        if !sto_core::protocol::verified::admission::historical_route(
            snapshot.routing_version,
            self.protection
                .as_ref()
                .expect("transaction epoch")
                .routing_version(),
        ) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "snapshot routing generation changed; create a new snapshot",
            ));
        }
        snapshot.check_local()?;
        if self.read_snapshot.is_some() {
            return Ok(());
        }
        self.read_snapshot = Some(snapshot);
        if self.store.logged_history() {
            // Switch both sides even if this caller never sends a Get.
            // Neither side can now publish. Only the revocable pin limits
            // the cutoff, so expiry does not depend on client activity.
            self.protection
                .as_mut()
                .expect("transaction epoch")
                .historical();
            self.with_protection(|this| {
                match this.remotes.call(this.store.owner, Action::SnapshotBegin)? {
                    Value::Done => this
                        .read_snapshot
                        .as_ref()
                        .expect("bound snapshot")
                        .check_registration(),
                    _ => Err(Error::new(ErrorCode::Transport, "snapshot binding failed")),
                }
            })?;
        }
        Ok(())
    }
    /// Point access uses the same captured routing epoch as routed scans.
    pub fn get_routed(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let target = self.with_protection(|this| this.routed_target(schema, table, key))?;
        self.get(&target, key)
    }
    pub fn mutate_routed(
        &mut self,
        schema: &crate::migration::Schema,
        table: TableKey,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        self.attempt(|this| {
            let target = this.routed_target(schema, table, key)?;
            this.mutate(&target, mutation, key, value)
        })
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
        if self.read_snapshot.is_none() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "paged scans require a read-only snapshot",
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
                if let Some(snapshot) = &this.read_snapshot {
                    snapshot.preflight_scan(&mut this.remotes, &segments)?;
                }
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
        let (limit, single_page) = limit;
        if let Some(snapshot) = &self.read_snapshot {
            snapshot.touch(&mut self.remotes, target.owner)?;
        }
        let identity = self.remotes.remote_identity(target.owner)?;
        let mut driver = crate::scan::Driver::new(target, identity, lower, upper, reverse)?;
        loop {
            if let Some(snapshot) = &self.read_snapshot {
                snapshot.check_local()?;
            }
            let request = driver.request()?;
            let response = self.remotes.call(
                target.owner,
                match &self.read_snapshot {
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

    fn check_read_snapshot(&self) -> Result<()> {
        self.read_snapshot
            .as_ref()
            .map_or(Ok(()), |pin| pin.check())
    }

    fn attempt<T>(&mut self, operation: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let result = self.with_protection(|this| {
            let result = operation(this)?;
            this.check_read_snapshot()?;
            Ok(result)
        });
        if self.read_snapshot.is_none() && self.read_only() {
            result.map_err(read_error)
        } else {
            result
        }
    }

    fn with_protection<T>(&mut self, operation: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let result = self
            .protection
            .as_ref()
            .expect("transaction epoch")
            .check()
            .and_then(|()| {
                self.read_snapshot
                    .as_ref()
                    .map_or(Ok(()), |pin| pin.check_local())
            })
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
            if key.len() > MAX_KEY {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "key exceeds protocol limit",
                ));
            }
            if let Some(snapshot) = &this.read_snapshot {
                snapshot.touch(&mut this.remotes, target.owner)?;
            }
            match this.remotes.call(
                target.owner,
                match &this.read_snapshot {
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
        if self.plain || self.read_snapshot.is_some() {
            return Err(Error::new(ErrorCode::Invalid, "attempt is read-only"));
        }
        let first_write = !self.wrote;
        self.wrote = true;
        self.attempt(|this| {
            if first_write {
                if let Some(ticket) = &this.ticket {
                    ticket.before_write(&this.store)?;
                }
            }
            if key.len() > MAX_KEY || value.len() > MAX_VALUE {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "mutation exceeds protocol limits",
                ));
            }
            this.remotes.bind_target(target, key)?;
            this.remotes
                .stage(target.owner, target.log_id, mutation, key, value)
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
    fn read_only(&self) -> bool {
        sto_core::protocol::verified::driver::may_read_only(
            self.wrote,
            self.handoff || self.receipt.is_some(),
        )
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
        let read_only = self.read_only();
        *self.client_last_read = read_only;
        if let Some(error) = self.failed.take() {
            return Err(after_abort(error, read_only, self.abort_inner()));
        }
        self.finished = true;
        // Keep the stream fenced through protocol execution and cleanup.
        *self.client_fenced = true;
        let owners = self.remotes.owners();
        let mut effects = NativeEffects {
            remotes: &mut self.remotes,
            store: &self.store,
            owners,
            proposal: MakoTimestamp::ZERO,
            durable: None,
            receipt: self.receipt.take(),
            registered: false,
        };
        if read_only {
            match commit::read_only(&mut effects) {
                Err(commit::ReadFailure::Cleanup(error)) => {
                    self.fence_after_failure(false);
                    return Err(read_cleanup_error(error));
                }
                Err(commit::ReadFailure::Validation(error)) => {
                    *self.client_fenced = false;
                    return Err(read_error(error));
                }
                Ok(()) => *self.client_fenced = false,
            }
            self.protection
                .as_ref()
                .expect("transaction epoch")
                .check()
                .map_err(read_error)?;
            if let Some(ticket) = &self.ticket {
                ticket.finish_read().map_err(read_error)?;
            }
            return Ok(());
        }
        let result = match commit::coordinate(&mut effects) {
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
        *self.client_fenced = matches!(&result, Err(error) if !matches!(error.code, ErrorCode::Conflict | ErrorCode::RouteChanged | ErrorCode::Busy | ErrorCode::Capacity | ErrorCode::Invalid));
        if *self.client_fenced {
            let registered = effects.registered;
            self.fence_after_failure(registered);
        }
        result
    }
    pub fn abort(mut self) -> Result<()> {
        self.abort_inner()
    }
    fn fence_after_failure(&mut self, registered: bool) {
        *self.client_fenced = true;
        // After registration, the journal tracks unfinished work. Before
        // registration (including explicit rollback), no Prepare can have
        // been sent. An unstaged local read cannot publish rows even when
        // its Abort reply is lost. Participants retain their own permits.
        // Keep uncertain writes and the routing guards of other scopes.
        self.retain_snapshot = !registered && (self.wrote || !self.store.local_history());
    }
    fn abort_inner(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        if self.failed.is_some() && self.read_snapshot.is_none() && self.read_only() {
            *self.client_last_read = true;
        }
        self.finished = true;
        self.remotes.abort().map_err(|error| {
            self.fence_after_failure(false);
            Error::new(
                ErrorCode::Unknown,
                format!("transaction cleanup was not confirmed: {error}"),
            )
        })
    }
}
impl Drop for Transaction<'_, '_> {
    fn drop(&mut self) {
        let _ = self.abort_inner();
        if let Some(ticket) = self.ticket.take() {
            // A confirmed cleanup is final even if the body panicked.
            ticket.finish(!*self.client_fenced, true);
        }
        if self.retain_snapshot {
            if let Some(protection) = self.protection.take() {
                self.store.quarantine(protection);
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
}
impl ReadEffects for NativeEffects<'_> {
    fn descriptor(&self) -> Result<journal::Transaction> {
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
        Ok(transaction)
    }
    fn validate_read(&mut self, member: usize, transaction: &journal::Transaction) -> Result<()> {
        match self.remotes.transaction_call(
            self.owners[member],
            TransactionAction::ValidateRead(transaction.clone()),
        )? {
            TransactionValue::ReadValidated => Ok(()),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "missing participant read validation",
            )),
        }
    }
}

impl Effects for NativeEffects<'_> {
    fn participants(&self) -> usize {
        self.owners.len()
    }
    fn lock(&mut self, member: usize) -> Result<()> {
        match self
            .remotes
            .transaction_call(self.owners[member], TransactionAction::Lock)?
        {
            TransactionValue::Locked { timestamp, durable } => {
                // The coordinator changes only the origin of the maximum
                // proposal. Accept only the allocator's minimum origin so
                // that substitution cannot lower a participant's proposal.
                if !timestamp.is_valid() || timestamp.origin() != 1 {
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
        let transaction = self.descriptor()?;
        self.store
            .journal
            .apply(&Record::Begin(transaction.clone()))?;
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
            TransactionValue::Completed(saved) if saved == outcome => Ok(()),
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

#[cfg(test)]
#[test]
fn native_client_canonicalizes_participants_before_an_attempt_can_save_them() {
    let network = Arc::new(Network::default());
    let open = |endpoint: &str| {
        Client::new(
            network.clone(),
            BTreeMap::from([(1, endpoint.to_owned())]),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(1),
        )
    };
    let client = open("127.0.0.1:08001").unwrap();
    assert_eq!(client.endpoints[&1], "127.0.0.1:8001");
    let invalid = open("node:8001").err().expect("participant hostname");
    assert_eq!(invalid.code, ErrorCode::Invalid);
    assert!(invalid.message.contains("IPv4"));
}
