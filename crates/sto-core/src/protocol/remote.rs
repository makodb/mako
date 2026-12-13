//! Remote participant identity and delivery, independent of SRPC and storage.
use crate::protocol::{
    contracts::{CommitLog, Transport},
    wire::*,
};
use std::{collections::BTreeMap, sync::Arc, time::{Duration, Instant}};
#[path = "remote_connection.rs"]
mod connections;
pub use connections::RemoteConnections;
#[path = "remote_maintenance.rs"]
mod maintenance;

struct Peer {
    incarnation: u64,
    sequence: u64,
    endpoint: String,
}
pub struct Remotes {
    cleanup_failure: Option<Error>,
    network: Arc<dyn Transport>,
    endpoints: Arc<BTreeMap<u32, String>>,
    replicas: BTreeMap<u32, ReplicaSet>,
    stream: Stream,
    identity: Identity,
    peers: BTreeMap<u32, Peer>,
    targets: BTreeMap<(u32, u16, Vec<u8>), Access>,
    log: Arc<dyn CommitLog>,
    timeout: Duration,
}
impl Remotes {
    pub fn transaction_id(&self) -> crate::protocol::journal::TransactionId {
        crate::protocol::journal::TransactionId {
            coordinator: self.stream.node,
            worker: self.stream.worker,
            incarnation: self.identity.incarnation,
            attempt: self.identity.attempt,
        }
    }
    pub fn owners(&self) -> Vec<u32> {
        self.peers.keys().copied().collect()
    }
    /// Eagerly enroll every configured owner. Call before any data access.
    /// Ordinary request delivery checks the selected endpoint's lease, attempt
    /// and sequence; the read-view request also checks the physical owner.
    pub fn capture_read_view(&mut self) -> Result<Vec<u32>> {
        self.capture_view(None)
    }
    pub fn capture_scoped_read_view(&mut self, scope: &crate::protocol::write_reservations::Scope) -> Result<Vec<u32>> {
        self.capture_view(Some(&scope.clone().into()))
    }
    pub fn capture_catalog_read_view(&mut self, scopes: &crate::protocol::scope_set::ScopeSet) -> Result<Vec<u32>> {
        self.capture_view(Some(scopes))
    }
    fn capture_view(&mut self, scopes: Option<&crate::protocol::scope_set::ScopeSet>) -> Result<Vec<u32>> {
        use crate::protocol::verified::read_view::Round;
        let owners: Vec<_> = self
            .endpoints
            .keys()
            .chain(self.replicas.keys())
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut round = Round::new(owners.len()).ok_or_else(|| {
            Error::new(ErrorCode::Capacity, "read view needs 1..=256 participants")
        })?;
        for (member, &owner) in owners.iter().enumerate() {
            let action = scopes.map_or(Action::CaptureReadView { owner }, |scopes| {
                if let [scope] = scopes.as_slice() {
                    Action::CaptureScopedReadView { owner, scope: scope.clone() }
                } else { Action::CaptureCatalogReadView { owner, scopes: scopes.clone() } }
            });
            if self.call(owner, action)? != Value::Done
                || !round.record_capture(member)
            {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "invalid read-view capture reply",
                ));
            }
        }
        if !round.begin_validation() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "incomplete read-view capture",
            ));
        }
        for (member, &owner) in owners.iter().enumerate() {
            let Value::ReadView(check) = self.call(owner, Action::CheckReadView { owner })? else {
                return Err(Error::new(ErrorCode::Transport, "missing read-view check"));
            };
            if !round.record_check(member, check.is_current()) {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "read view changed during capture",
                ));
            }
        }
        if !round.ready() {
            return Err(Error::new(ErrorCode::Invalid, "read view is not certified"));
        }
        Ok(owners)
    }
    /// Ask every original owner, retaining partial exclusion on a typed refusal.
    /// The native caller supplies live Reserved ownership and preserves this
    /// transaction on Pending/Capacity. Errors require original-ID cleanup.
    pub fn exclude_readers(
        &mut self,
        owners: &[u32],
        scope: &crate::protocol::write_reservations::Scope,
        sources: Option<&BTreeMap<u32, crate::protocol::read_lease::Id>>,
    ) -> Result<crate::protocol::reader_exclusion::Admission> {
        use crate::protocol::reader_exclusion::Admission;
        if owners.is_empty()
            || owners != self.owners()
            || sources.is_some_and(|sources| {
                sources.keys().copied().collect::<Vec<_>>() != owners
                    || sources.iter().any(|(&owner, id)| {
                        id.owner != owner || id.incarnation == 0 || id.serial == 0
                    })
            })
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "reader exclusion membership or source changed",
            ));
        }
        let mut admission = Admission::Granted;
        for &owner in owners {
            let Value::ReaderExclusion(reply) = self.call(
                owner,
                Action::ExcludeReaders {
                    owner,
                    scope: scope.clone(),
                    source: sources.and_then(|sources| sources.get(&owner)).copied(),
                },
            )?
            else {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing reader exclusion reply",
                ));
            };
            match reply {
                Admission::Capacity => admission = Admission::Capacity,
                Admission::Pending if admission != Admission::Capacity => {
                    admission = Admission::Pending
                }
                _ => (),
            }
        }
        Ok(admission)
    }
    /// Exclude sibling and foreign readers for this exact writer alias.
    /// Partial gates stay owned by the original transaction until completion.
    pub fn exclude_catalog_alias_readers(
        &mut self,
        owners: &[u32],
        view: &crate::protocol::catalog_view::Descriptor,
        sources: Option<&BTreeMap<u32, crate::protocol::read_lease::Id>>,
    ) -> Result<crate::protocol::reader_exclusion::Admission> {
        use crate::protocol::reader_exclusion::Admission;
        if owners.is_empty()
            || owners != self.owners()
            || sources.is_some_and(|sources| {
                sources.keys().copied().collect::<Vec<_>>() != owners
                    || sources.iter().any(|(&owner, id)| {
                        id.owner != owner || id.incarnation == 0 || id.serial == 0
                    })
            })
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "reader exclusion membership or source changed",
            ));
        }
        let mut admission = Admission::Granted;
        for &owner in owners {
            let reply = match self.call(owner, Action::CatalogView {
                owner, view: view.clone(),
                operation: crate::protocol::catalog_view::Operation::ExcludeReaders {
                    source: sources.and_then(|sources| sources.get(&owner)).copied(),
                },
            })? {
                Value::CatalogView { view: actual,
                    reply: crate::protocol::catalog_view::Reply::ReaderExclusion(reply) }
                    if actual == *view => reply,
                _ => return Err(Error::new(ErrorCode::Transport, "missing or mismatched alias exclusion reply")),
            };
            match reply {
                Admission::Capacity => admission = Admission::Capacity,
                Admission::Pending if admission != Admission::Capacity => {
                    admission = Admission::Pending
                }
                _ => (),
            }
        }
        Ok(admission)
    }
    /// A stale result keeps the retained view; transport/storage errors retain
    /// their ordinary cleanup requirements. No participant may be added here.
    pub fn read_view_is_current(&mut self, owners: &[u32]) -> Result<bool> {
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "read-view membership changed",
            ));
        }
        for &owner in owners {
            if !self.peers.contains_key(&owner) {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "read-view participant disappeared",
                ));
            }
            let Value::ReadView(check) = self.call(owner, Action::CheckReadView { owner })? else {
                return Err(Error::new(ErrorCode::Transport, "missing read-view check"));
            };
            if !check.is_current() {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Distinguish a stale base from a writer that may still abort. Check the
    /// complete original set so a later stale owner wins over earlier busy
    /// owners. Authority/transport errors remain errors, never typed refusals.
    pub fn read_view_admission(&mut self, owners: &[u32]) -> Result<crate::protocol::write_reservations::Admission> {
        use crate::protocol::write_reservations::Admission;
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(ErrorCode::Invalid, "read-view membership changed"));
        }
        let mut admission = Admission::Admitted;
        for &owner in owners {
            let Value::ReadView(check) = self.call(owner, Action::CheckReadView { owner })? else {
                return Err(Error::new(ErrorCode::Transport, "missing read-view check"));
            };
            if check.is_current() { continue; }
            if check.captured_epoch != check.current_epoch {
                return Err(Error::new(ErrorCode::Conflict, "writer storage epoch changed"));
            }
            if check.captured_generation != check.current_generation {
                admission = Admission::SnapshotChanged;
            } else if admission == Admission::Admitted {
                admission = Admission::WriterBusy;
            }
        }
        Ok(admission)
    }
    pub fn heartbeat(&mut self) -> Result<()> {
        for owner in self.owners() {
            if self.call(owner, Action::Heartbeat { owner })? != Value::Done {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing heartbeat acknowledgement",
                ));
            }
        }
        Ok(())
    }
    /// Export the already certified participants at their original endpoints.
    /// The caller must cache one owner for this set and activate it only after
    /// every participant acknowledges physical transaction completion.
    pub fn export_read_views(&mut self, owners: &[u32]) -> Result<RemoteReadViews> {
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(ErrorCode::Invalid, "read-view membership changed"));
        }
        let mut views = RemoteReadViews {
            network: self.network.clone(),
            peers: BTreeMap::new(),
            timeout: self.timeout,
        };
        for &owner in owners {
            let Value::OwnedReadView(id) = self.call(owner, Action::ExportReadView { owner })? else {
                return Err(Error::new(ErrorCode::Transport, "missing exported read view"));
            };
            if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                return Err(Error::new(ErrorCode::Transport, "invalid exported read identity"));
            }
            views.peers.insert(owner, (self.peers[&owner].endpoint.clone(), id));
        }
        Ok(views)
    }
    /// Retain one exact alias on every original owner. Dropping a partial set
    /// closes every acknowledged lease; uncertain replies still fail the source
    /// transaction and require its ordinary cleanup.
    pub fn export_catalog_read_views(
        &mut self,
        owners: &[u32],
        view: &crate::protocol::catalog_view::Descriptor,
    ) -> Result<RemoteReadViews> {
        use crate::protocol::catalog_view::{Operation, Reply};
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(ErrorCode::Invalid, "alias export membership changed"));
        }
        let mut views = RemoteReadViews {
            network: self.network.clone(),
            peers: BTreeMap::new(),
            timeout: self.timeout,
        };
        for &owner in owners {
            let value = self.call(owner, Action::CatalogView {
                owner, view: view.clone(), operation: Operation::Export,
            })?;
            let id = match value {
                Value::CatalogView { view: actual, reply: Reply::Exported(id) } if actual == *view => id,
                _ => return Err(Error::new(ErrorCode::Transport, "missing or mismatched alias export")),
            };
            if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                return Err(Error::new(ErrorCode::Transport, "invalid alias export identity"));
            }
            views.peers.insert(owner, (self.peers[&owner].endpoint.clone(), id));
        }
        Ok(views)
    }
    pub fn members(&self) -> Vec<crate::protocol::journal::Member> {
        self.peers
            .iter()
            .map(|(&owner, peer)| {
                let mut endpoints = vec![peer.endpoint.clone()];
                if let Some(replicas) = self.replicas.get(&owner) {
                    for endpoint in &replicas.endpoints {
                        if !endpoints.contains(endpoint) {
                            endpoints.push(endpoint.clone());
                        }
                    }
                }
                crate::protocol::journal::Member {
                    owner,
                    endpoints,
                    lease: peer.incarnation,
                }
            })
            .collect()
    }
    pub fn transaction_call(
        &self,
        owner: u32,
        action: TransactionAction,
    ) -> Result<TransactionValue> {
        let peer = self.peers.get(&owner).ok_or_else(|| {
            Error::new(
                ErrorCode::Invalid,
                "transaction participant is not enrolled",
            )
        })?;
        let id = self.transaction_id();
        let reply = self.network.call(
            &peer.endpoint,
            Message::Transaction(TransactionRequest {
                id,
                lease: peer.incarnation,
                term: self.identity.term,
                action,
            }),
            self.timeout,
        )?;
        match reply {
            Reply::Transaction(response) if response.id == id && response.owner == owner => {
                response.result
            }
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "transaction reply identity mismatch",
            )),
        }
    }

    fn select(&mut self, owner: u32) -> Result<()> {
        if !self.peers.contains_key(&owner) {
            let endpoint = if let Some(replicas) = self.replicas.get(&owner) {
                self.network.find_leader(owner, replicas, self.timeout)?
            } else {
                self.endpoints
                    .get(&owner)
                    .cloned()
                    .ok_or_else(|| Error::new(ErrorCode::Invalid, "missing shard endpoint"))?
            };
            let incarnation = match self.network.call(
                &endpoint,
                Message::OpenStream {
                    stream: self.stream,
                    nonce: self.identity.incarnation,
                },
                self.timeout,
            )? {
                Reply::OpenStream(result) => result?,
                Reply::Error(error) => return Err(error),
                _ => {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "invalid stream claim reply",
                    ))
                }
            };
            self.peers.insert(
                owner,
                Peer {
                    incarnation,
                    sequence: 0,
                    endpoint,
                },
            );
        }
        Ok(())
    }
    pub fn call(&mut self, owner: u32, action: Action) -> Result<Value> {
        self.select(owner)?;
        // A lost initial reply may leave a remote session requiring ABORT.
        let peer = self
            .peers
            .get_mut(&owner)
            .expect("selected participant endpoint");
        peer.sequence = peer.sequence.checked_add(1).ok_or_else(|| {
            Error::new(
                ErrorCode::Capacity,
                "participant request sequence exhausted",
            )
        })?;
        let identity = Identity {
            incarnation: peer.incarnation,
            sequence: peer.sequence,
            ..self.identity
        };
        let reply = self.network.call(
            &peer.endpoint,
            Message::Participant(Request {
                stream: self.stream,
                identity,
                action,
            }),
            self.timeout,
        )?;
        match reply {
            Reply::Participant(response) if response.identity == identity => response.result,
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "reply does not match pending participant identity",
            )),
        }
    }
    fn all(&mut self, action: Action) -> Result<()> {
        let owners: Vec<_> = self.peers.keys().copied().collect();
        let mut failure = None;
        for owner in owners {
            // Send cleanup to every peer even when an earlier ABORT failed.
            if let Err(error) = self.call(owner, action.clone()) {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

/// Transport ownership only. The runtime wraps this set with the source
/// transaction's completion state and original routing protection. No operation
/// discovers a replacement leader or opens a new participant.
pub struct RemoteReadViews {
    network: Arc<dyn Transport>,
    peers: BTreeMap<u32, (String, crate::protocol::read_lease::Id)>,
    timeout: Duration,
}
/// Facts for a possible successor. This does not open or admit a transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SuccessorState {
    Current,
    WriterPending,
    Changed,
}

/// Completed catalog publication with no foreign mutation since capture.
/// The original retained lease binds these facts to one storage incarnation.
pub struct CatalogPublication {
    pub owner: u32,
    pub epoch: u64,
    pub captured: u64,
    pub published: u64,
}

impl RemoteReadViews {
    /// Certify base plus original-source effects using every original lease.
    /// Current generation must equal captured generation plus the participant's
    /// attested mutation count. A later writer cannot invalidate that identity;
    /// its larger generation will differ when a new view is captured.
    pub fn catalog_publication(&self, deadline: Instant) -> Result<Option<Vec<CatalogPublication>>> {
        if self.peers.is_empty() {
            return Err(Error::new(ErrorCode::Invalid, "empty publication read view"));
        }
        let mut facts = Vec::with_capacity(self.peers.len());
        for (index, &owner) in self.peers.keys().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::new(ErrorCode::Transport, "publication check deadline"));
            }
            let timeout = remaining / (self.peers.len() - index) as u32;
            let ReadViewValue::Successor { check, own_mutations } =
                self.call(owner, ReadViewAction::CheckSuccessor, timeout)? else {
                return Err(Error::new(ErrorCode::Transport, "missing publication facts"));
            };
            if !check.is_successor(own_mutations) { return Ok(None); }
            facts.push(CatalogPublication {
                owner, epoch: check.captured_epoch,
                captured: check.captured_generation, published: check.current_generation,
            });
        }
        Ok(Some(facts))
    }
    /// Original lease capabilities, never replacement views. The owning client
    /// must establish completion and authority before transferring them.
    pub fn source_leases(&self) -> BTreeMap<u32, crate::protocol::read_lease::Id> {
        self.peers.iter().map(|(&owner, (_, id))| (owner, *id)).collect()
    }
    /// Check every original participant without replacing endpoints or leases.
    /// A stale generation or pending writer leaves the old reader usable.
    pub fn successor_state(&self, deadline: Instant) -> Result<SuccessorState> {
        if self.peers.is_empty() {
            return Err(Error::new(ErrorCode::Invalid, "empty successor read view"));
        }
        let mut state = SuccessorState::Current;
        for (index, &owner) in self.peers.keys().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::new(ErrorCode::Transport, "successor check deadline"));
            }
            let timeout = remaining / (self.peers.len() - index) as u32;
            let ReadViewValue::Successor { check, own_mutations } =
                self.call(owner, ReadViewAction::CheckSuccessor, timeout)? else {
                return Err(Error::new(ErrorCode::Transport, "missing successor facts"));
            };
            if check.is_successor(own_mutations) { continue; }
            if check.captured_epoch != check.current_epoch {
                return Err(Error::new(ErrorCode::Conflict, "successor storage epoch changed"));
            }
            if check.captured_generation.checked_add(own_mutations) != Some(check.current_generation) {
                state = SuccessorState::Changed;
            } else if state == SuccessorState::Current {
                state = SuccessorState::WriterPending;
            }
        }
        Ok(state)
    }

    pub fn call(&self, owner: u32, action: ReadViewAction, timeout: Duration) -> Result<ReadViewValue> {
        if timeout.is_zero() || !action.valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid retained read request"));
        }
        let (endpoint, id) = self.peers.get(&owner).ok_or_else(|| {
            Error::new(ErrorCode::RouteChanged, "owner is outside the exported read view")
        })?;
        match self.network.call(endpoint, Message::ReadView(ReadViewRequest {
            id: *id, action,
        }), timeout.min(self.timeout))? {
            Reply::ReadView(reply) if reply.id == *id => reply.result,
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(ErrorCode::Transport, "read-view reply identity mismatch")),
        }
    }
    /// Share one deadline across the complete set, including close after failure.
    pub fn all(&self, action: ReadViewAction, deadline: Instant) -> Result<()> {
        if self.visit_all(action, deadline)? { Ok(()) } else {
            Err(Error::new(ErrorCode::Transport, "retained read maintenance deadline"))
        }
    }
    /// Background renewal may defer unvisited members when its shared work
    /// budget ends. Only true confirms renewal of the complete original set.
    pub fn renew_with_budget(&self, deadline: Instant) -> Result<bool> {
        self.visit_all(ReadViewAction::Renew, deadline)
    }
    fn visit_all(&self, action: ReadViewAction, deadline: Instant) -> Result<bool> {
        maintenance::visit(self.peers.keys(), deadline, Instant::now, |&owner, timeout| {
            self.call(owner, action.clone(), timeout).and_then(|value| {
                if value == ReadViewValue::Done { Ok(()) } else {
                    Err(Error::new(ErrorCode::Transport, "missing read-view acknowledgement"))
                }
            })
        })
    }
}
impl Drop for RemoteReadViews {
    fn drop(&mut self) {
        // A lost close may have executed. The server's finite lease owns any
        // remainder; releasing it never clears transaction quarantine.
        let _ = self.all(ReadViewAction::Close, Instant::now() + Duration::from_secs(1));
    }
}
impl Remotes {
    pub fn new(
        network: Arc<dyn Transport>,
        endpoints: Arc<BTreeMap<u32, String>>,
        replicas: BTreeMap<u32, ReplicaSet>,
        stream: Stream,
        identity: Identity,
        log: Arc<dyn CommitLog>,
        timeout: Duration,
    ) -> Self {
        Self {
            network,
            endpoints,
            replicas,
            stream,
            identity,
            log,
            timeout,
            peers: BTreeMap::new(),
            targets: BTreeMap::new(),
            cleanup_failure: None,
        }
    }
    pub fn identity(&self) -> Identity {
        self.identity
    }
    pub fn remote_identity(&mut self, owner: u32) -> Result<Identity> {
        self.select(owner)?;
        Ok(Identity {
            incarnation: self.peers[&owner].incarnation,
            ..self.identity
        })
    }
    pub fn take_cleanup_failure(&mut self) -> Option<Error> {
        self.cleanup_failure.take()
    }
    pub fn bind_target(&mut self, target: &Target, key: &[u8]) -> Result<()> {
        if self.targets.iter().any(|((owner, id, _), access)| {
            *owner == target.owner && *id == target.log_id && access.table != target.access.table
        }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "remote log ID identifies two physical tables",
            ));
        }
        let slot = self
            .targets
            .entry((target.owner, target.log_id, key.to_vec()))
            .or_insert_with(|| target.access.clone());
        if slot != &target.access {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "remote table route changed during transaction",
            ));
        }
        Ok(())
    }
}

impl Remotes {
    pub fn stage(
        &mut self,
        shard: u32,
        table: u16,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        let access = self
            .targets
            .get(&(shard, table, key.to_vec()))
            .cloned()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "remote table was not resolved"))?;
        self.call(
            shard,
            Action::Stage {
                writes: vec![Write {
                    access,
                    mutation,
                    key: key.to_vec(),
                    value: value.to_vec(),
                }],
            },
        )
        .map(|_| ())
    }
    pub fn timestamp(&mut self) -> Result<MakoTimestamp> {
        let mut maximum = MakoTimestamp::ZERO;
        for owner in self.peers.keys().copied().collect::<Vec<_>>() {
            match self.call(owner, Action::Timestamp)? {
                Value::Timestamp(timestamp) => maximum = maximum.max(timestamp),
                _ => {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing participant timestamp",
                    ))
                }
            }
        }
        Ok(maximum)
    }
    pub fn validate(&mut self) -> Result<()> {
        self.all(Action::Validate)
    }
    pub fn install(&mut self, timestamp: MakoTimestamp) -> Result<()> {
        self.all(Action::Install { timestamp })
    }
    pub fn abort(&mut self) -> Result<()> {
        self.all(Action::Abort).map_err(|error| {
            let error = Error::new(
                ErrorCode::Unknown,
                format!("remote cleanup was not confirmed: {error}"),
            );
            self.cleanup_failure = Some(error.clone());
            error
        })
    }
    pub fn log(&mut self, bytes: &[u8], commit_time: CommitTime) -> Result<()> {
        self.log.append(bytes, commit_time)
    }
}

use crate::clock::distributed::CommitTime;

use crate::clock::MakoTimestamp;
