//! Backend contracts; see docs/developer/upper-layer-contracts.md.
use crate::protocol::wire::*;
use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

/// Owned request/reply transport. Replies may be lost and a failed call may
/// already have executed remotely. Implementations use configured trusted peers
/// and never silently replay transaction bodies. Per-request identity
/// validation belongs to the protocol caller. See the contract document.
pub trait Transport: Send + Sync {
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply>;

    /// Discovery observes authority but does not pin it. A transaction selects
    /// its endpoint once, then retains that participant for the entire attempt.
    fn find_leader(&self, owner: u32, replicas: &ReplicaSet, timeout: Duration) -> Result<String> {
        discover_leader(self, owner, replicas, timeout).map(|(endpoint, _)| endpoint)
    }
}

/// Treat a member's directory as hints only, even if it claims leadership.
/// Every candidate must confirm the same owner, group and term in a fresh
/// round. The caller pins that endpoint only for its next transaction attempt.
pub fn discover_leader<T: Transport + ?Sized>(
    network: &T,
    owner: u32,
    replicas: &ReplicaSet,
    timeout: Duration,
) -> Result<(String, ReplicaStatus)> {
    use crate::replica_address::advertised;
    const RPC_LIMIT: Duration = Duration::from_millis(500);
    let start = Instant::now();
    let remaining = || timeout.saturating_sub(start.elapsed());
    let matches = |s: &ReplicaStatus| {
        s.owner == owner && s.group == Some(replicas.group) && s.durable_receipts
    };
    let mut pending = VecDeque::new();
    let mut seen = BTreeSet::new();
    for seed in replicas.endpoints.iter().take(ReplicaSet::MAX_SERVERS) {
        let endpoint = advertised(seed).map_err(|why| Error::new(ErrorCode::Invalid, why))?;
        if seen.insert(endpoint.clone()) {
            pending.push_back(endpoint);
        }
    }
    // Bound both memory and the number of probes, even across a cycle
    // of stale directories or a different list in every single reply.
    for _ in 0..ReplicaSet::MAX_SERVERS {
        let Some(endpoint) = pending.pop_front() else {
            break;
        };
        let left = remaining();
        let budget = RPC_LIMIT.min(if pending.is_empty() { left } else { left / 2 });
        if budget.is_zero() {
            break;
        }
        let Ok(Reply::ReplicaStatus(status)) =
            network.call(&endpoint, Message::ReplicaStatus, budget)
        else {
            continue;
        };
        if !matches(&status) {
            continue;
        }
        for hint in status.endpoints.iter().take(ReplicaSet::MAX_SERVERS) {
            if seen.len() >= 2 * ReplicaSet::MAX_SERVERS {
                break;
            }
            if let Ok(address) = advertised(hint) {
                if seen.insert(address.clone()) {
                    pending.push_back(address);
                }
            }
        }
        // A leader hint only reorders a committed directory. Never dial
        // an arbitrary address from a separate hint field.
        if let Some(leader) = status
            .leader_endpoint
            .as_deref()
            .and_then(|s| advertised(s).ok())
        {
            if let Some(index) = pending.iter().position(|p| *p == leader) {
                pending.swap(0, index);
            }
        }
        if !status.leader || !status.healthy {
            continue;
        }
        let left = remaining();
        let budget = RPC_LIMIT.min(if pending.is_empty() { left } else { left / 2 });
        if budget.is_zero() {
            break;
        }
        let challenge = Message::ConfirmLeader {
            owner,
            group: replicas.group,
            term: status.term,
            timeout_ms: budget.as_millis().max(1) as u32,
        };
        if let Ok(Reply::LeaderConfirmed(current)) = network.call(&endpoint, challenge, budget) {
            if matches(&current)
                && current.term == status.term
                && current.leader
                && current.healthy
                && !remaining().is_zero()
            {
                return Ok((endpoint, current));
            }
        }
    }
    Err(Error::new(
        ErrorCode::RouteChanged,
        "no healthy leader confirmed a quorum in the replica group",
    ))
}

/// One affine execution worker. The lane validates identity, bounds and sequence
/// before execute. A new attempt requires cleanup of previous unprepared work,
/// fresh admission and retained table/epoch ownership. The native runtime handles
/// Lock, Prepare and Decide outside this execution interface. Frozen work must
/// remain owned by the retained service until its saved outcome completes;
/// ordinary request or listener teardown cannot roll it back.
pub trait ParticipantEngine {
    /// A frozen participant must reject further execution without replacing its
    /// retained admission/receipt state. Terminal 2PC commands have a separate
    /// transaction identity and are dispatched by the retained worker service.
    fn accepts(&self, _action: &Action) -> bool {
        true
    }
    fn minimum_term(&self) -> u32;
    fn execute(&mut self, request: &Request, begin: bool) -> Result<Value>;
    fn release_terminal(&mut self);
    fn retain_uncertain(&mut self);
}

/// Shared transaction-log contract for MemoryLog, LocalLog and ReplicatedLog.
/// Every backend owns its journal; callers never synthesize a memory fallback.
pub trait CommitLog: crate::protocol::journal::Journal {
    /// A successful barrier covers every previously completed transaction.
    fn sync_wal(&self) -> Result<()> {
        Err(Error::new(ErrorCode::Invalid, "no journal sync available"))
    }

    /// Numbered transactions require an authoritative single-database log.
    /// A multi-owner deployment must retain all 2PC records.
    fn sessions(&self) -> Option<&dyn crate::protocol::sessions::Sessions> {
        None
    }
    /// Query the applied retention status or submit an authoritative update.
    fn history(&self, _change: Option<HistoryOptions>) -> Result<HistoryStatus> {
        Err(Error::new(
            ErrorCode::Invalid,
            "history settings unavailable",
        ))
    }
    fn storage_property(&self, _name: &str) -> Result<Option<u64>> {
        Err(Error::new(
            ErrorCode::Invalid,
            "storage properties unavailable",
        ))
    }
    /// Read-only HLC access to committed application history. No global closed
    /// timestamp is implied. Callers retain authority and routing protection.
    fn snapshot_get(
        &self,
        _table: u16,
        _key: &[u8],
        _at: crate::clock::MakoTimestamp,
    ) -> Result<Option<Vec<u8>>> {
        Err(Error::new(
            ErrorCode::Invalid,
            "historical reads unavailable",
        ))
    }
    fn snapshot_scan(
        &self,
        _table: u16,
        _lower: Bound,
        _upper: Bound,
        _reverse: bool,
        _limit: usize,
        _at: crate::clock::MakoTimestamp,
    ) -> Result<Vec<Row>> {
        Err(Error::new(
            ErrorCode::Invalid,
            "historical scans unavailable",
        ))
    }

    /// Has restart recovery, independently of whether acknowledgements are
    /// synchronously durable. MemoryLog must never advertise this capability.
    fn persistent(&self) -> bool {
        false
    }
    /// Submit only under the authority that admitted an internal operation.
    /// The implementation must bind the proposal itself to this term, not just
    /// inspect leadership before calling an unqualified append.
    fn apply_at(
        &self,
        _: &crate::protocol::journal::Record,
        _: u64,
    ) -> Result<crate::protocol::journal::Entry> {
        Err(crate::protocol::wire::Error::new(
            crate::protocol::wire::ErrorCode::Invalid,
            "log cannot bind proposal authority",
        ))
    }
    /// Publish a recoverable engine/protocol checkpoint and compact the log.
    fn checkpoint(&self) -> Result<(u64, u64)> {
        Err(crate::protocol::wire::Error::new(
            crate::protocol::wire::ErrorCode::Invalid,
            "this log has no durable checkpoint",
        ))
    }
    /// Serialize physical installation with checkpoint export. The callback
    /// runs on the participant's affine worker, exactly once. Persistent logs
    /// retain the saved Complete effect until this publication succeeds.
    fn publish(
        &self,
        _: crate::protocol::journal::TransactionId,
        effect: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        effect()
    }
    fn ready(&self) -> bool {
        self.health().is_ok()
    }
    fn health(&self) -> Result<()> {
        Ok(())
    }
    /// Storage failures published independently of Raft. An observer must
    /// be able to sample this without I/O, the apply lock or a new Raft read.
    /// Admission still uses the authoritative health and term checks.
    fn published_fault(&self) -> Option<&'static str> {
        None
    }
    fn shutdown(&self) {}
    fn replica_status(&self, owner: u32) -> ReplicaStatus {
        ReplicaStatus {
            owner,
            group: None,
            leader: true,
            term: 0,
            healthy: true,
            stalled: None,
            durable_receipts: false,
            ..ReplicaStatus::default()
        }
    }
    fn retains_gateway_receipts(&self) -> bool {
        false
    }
    /// Legacy requests carry no token. A numbered session must reject this
    /// lookup even when the request bytes match a committed operation.
    fn gateway_receipt(&self, request: &GatewayRequest) -> Result<Option<GatewayResponse>> {
        self.gateway_receipt_for(request.client.into(), request)
    }
    /// Read a committed storage answer under current log authority. Check the
    /// full key and number against the same live prefix as the receipt.
    fn gateway_receipt_for(
        &self,
        _: crate::protocol::sessions::SessionKey,
        _: &GatewayRequest,
    ) -> Result<Option<GatewayResponse>> {
        Ok(None)
    }
    fn append_gateway(
        &self,
        bytes: &[u8],
        commit_time: CommitTime,
        _: &GatewayReceipt,
    ) -> Result<()> {
        self.append(bytes, commit_time)
    }
    fn admit(&self) -> Result<Box<dyn CommitPermit>> {
        Ok(Box::new(()))
    }
    /// Standalone scans share one deadline across attempts. A backend with
    /// blocking authority checks must limit that wait to the remaining time.
    fn admit_until(&self, _deadline: Instant) -> Result<Box<dyn CommitPermit>> {
        self.admit()
    }
    /// Return success only after the configured durability contract is met.
    /// A failure occurs after local installation and therefore fences the lane.
    fn append(&self, bytes: &[u8], commit_time: CommitTime) -> Result<()>;
}
pub trait CommitPermit: Send + Sync {
    /// Bind this worker's live locks to one single-owner internal transaction
    /// until the permit drops. A successor may finish that exact transaction.
    fn own_internal(&mut self, _transaction: &super::journal::Transaction) -> Result<()> {
        Err(Error::new(
            ErrorCode::Invalid,
            "internal recovery unavailable",
        ))
    }
    /// Close admission and inspect only the bound transaction in the applied
    /// prefix. Busy while one of its proposals could still take effect. Only
    /// irrevocable outcomes may be used without a new leader read barrier.
    fn internal_entry(&self) -> Result<Option<super::journal::Entry>> {
        Err(Error::new(
            ErrorCode::Invalid,
            "internal recovery unavailable",
        ))
    }
    /// A current read must pass the time fences normally checked at the
    /// first vote. Volatile logs have no retained or closed history.
    fn check_read_time(&self, _at: crate::clock::MakoTimestamp) -> Result<()> {
        self.check()
    }
    /// Establish that a sharded read cannot race a first vote through this
    /// HLC. This needs the same authority and application gate as admission.
    fn close_history(&self, _at: crate::clock::MakoTimestamp) -> Result<()> {
        Err(Error::new(
            ErrorCode::Invalid,
            "sharded history unavailable",
        ))
    }
    /// Only after an irreversible switch to historical reads. Keep the
    /// authority check, but allow retention to depend on the snapshot pin.
    fn historical(&mut self) {}
    fn authority(&self) -> Option<u64> {
        None
    }
    fn check(&self) -> Result<()>;
}
impl CommitPermit for () {
    fn check(&self) -> Result<()> {
        Ok(())
    }
}

use crate::clock::distributed::CommitTime;
