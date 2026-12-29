//! Backend contracts; see docs/developer/upper-layer-contracts.md.
use crate::protocol::wire::*;
use std::time::Duration;

/// Owned request/reply transport. Replies may be lost and a failed call may
/// already have executed remotely. Implementations use configured trusted peers
/// and never silently replay transaction bodies. Per-request identity
/// validation belongs to the protocol caller. See the contract document.
pub trait Transport: Send + Sync {
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply>;

    /// Discovery observes authority but does not pin it. A transaction selects
    /// its endpoint once, then retains that participant for the entire attempt.
    fn find_leader(&self, owner: u32, replicas: &ReplicaSet, timeout: Duration) -> Result<String> {
        for endpoint in &replicas.endpoints {
            if let Ok(Reply::ReplicaStatus(status)) = self.call(
                endpoint,
                Message::ReplicaStatus,
                timeout.min(Duration::from_millis(500)),
            ) {
                if status.owner == owner
                    && status.group == Some(replicas.group)
                    && status.leader
                    && status.healthy
                    && status.durable_receipts
                {
                    return Ok(endpoint.clone());
                }
            }
        }
        Err(Error::new(
            ErrorCode::RouteChanged,
            "no healthy leader in configured replica group",
        ))
    }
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
    /// Return success only after the configured durability contract is met.
    /// A failure occurs after local installation and therefore fences the lane.
    fn append(&self, bytes: &[u8], commit_time: CommitTime) -> Result<()>;
}
pub trait CommitPermit: Send + Sync {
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
