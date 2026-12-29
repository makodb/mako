//! Manager effects for live replica groups. Raft alone decides voter quorums.
#[cfg(feature = "logging")]
use crate::manager::registry::{Promotion, Registry};
use crate::{
    manager::registry::Receipt,
    rpc::{advertised, Network},
    wire::*,
};
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "logging", test))]
use std::time::Duration;

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}

/// Node configuration and manager wire types are also available to clients
/// built without the Raft engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromotionLimits {
    pub max_entries: u64,
    pub max_bytes: u64,
}
impl Default for PromotionLimits {
    fn default() -> Self {
        Self {
            max_entries: 5_000,
            max_bytes: 2 << 20,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearnerStatus {
    pub id: u16,
    pub matched: u64,
    pub last: u64,
    pub entries_behind: u64,
    pub bytes_behind: u128,
    pub offline: bool,
    pub snapshot_required: bool,
    pub installing_snapshot: bool,
    pub ready: bool,
}

#[cfg(feature = "logging")]
impl From<PromotionLimits> for raft_host::PromotionLimits {
    fn from(p: PromotionLimits) -> Self {
        Self {
            max_entries: p.max_entries,
            max_bytes: p.max_bytes,
        }
    }
}
#[cfg(feature = "logging")]
impl From<raft_host::PromotionLimits> for PromotionLimits {
    fn from(p: raft_host::PromotionLimits) -> Self {
        Self {
            max_entries: p.max_entries,
            max_bytes: p.max_bytes,
        }
    }
}
#[cfg(feature = "logging")]
impl From<raft_host::LearnerStatus> for LearnerStatus {
    fn from(s: raft_host::LearnerStatus) -> Self {
        Self {
            id: s.id,
            matched: s.matched,
            last: s.last,
            entries_behind: s.entries_behind,
            bytes_behind: s.bytes_behind,
            offline: s.offline,
            snapshot_required: s.snapshot_required,
            installing_snapshot: s.installing_snapshot,
            ready: s.ready,
        }
    }
}

#[cfg(feature = "logging")]
impl crate::node::Handle {
    /// Set this replica's promotion limits without changing its identity or
    /// the current configuration. Both limits take effect in one owner event.
    pub fn set_promotion_limits(&self, limits: PromotionLimits) -> Result<()> {
        let result = if let Some(host) = self.store.raft.get() {
            host.set_promotion_limits(limits.into())
        } else if let Some(host) = self.store.local.get().and_then(|log| log.local_host()) {
            host.set_promotion_limits(limits.into())
        } else {
            return Err(Error::new(ErrorCode::Invalid, "Raft is not configured"));
        };
        result.map_err(|e| Error::new(ErrorCode::Busy, e.to_string()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReplicaChange {
    AddLearner {
        id: u16,
        raft: String,
        endpoint: String,
    },
    Promote(u16),
    Remove(u16),
}

impl ReplicaChange {
    pub(crate) fn normalize(&mut self) -> Result<()> {
        if let Self::AddLearner { id, raft, endpoint } = self {
            if *id == u16::MAX {
                return Err(invalid("server ID 65535 is reserved"));
            }
            *raft = advertised(raft)?;
            *endpoint = advertised(endpoint)?;
            if raft == endpoint {
                return Err(invalid("Raft and transaction addresses must differ"));
            }
        }
        Ok(())
    }
}

#[cfg(feature = "logging")]
pub(crate) fn admission_error(error: raft_host::AdmissionError) -> Error {
    use raft_host::AdmissionError;
    let code = match error {
        AdmissionError::InvalidMembership(reason) => return invalid(&reason),
        AdmissionError::TooLarge => return invalid("membership entry too large"),
        AdmissionError::NotLeader { .. } => ErrorCode::RouteChanged,
        AdmissionError::Unknown => ErrorCode::Unknown,
        _ => ErrorCode::Busy,
    };
    Error::new(code, format!("membership admission: {error}"))
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub id: u16,
    pub address: String,
    pub endpoint: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub group: u64,
    pub index: u64,
    pub membership_confirmed: usize,
    pub membership_confirmation_index: u64,
    pub voters: Vec<Peer>,
    pub learners: Vec<Peer>,
    pub removed: Vec<u16>,
    pub promotion: PromotionLimits,
    pub learner_status: Vec<LearnerStatus>,
}
impl Report {
    pub fn contains_change(&self, change: &ReplicaChange) -> bool {
        // The caller may still have the original spelling of an accepted
        // address. Compare the same pair used by admission and the journal.
        let mut change = change.clone();
        if change.normalize().is_err() {
            return false;
        }
        match &change {
            ReplicaChange::AddLearner { id, raft, endpoint } => self
                .learners
                .iter()
                .chain(&self.voters)
                .any(|p| p.id == *id && p.address == *raft && p.endpoint == *endpoint),
            ReplicaChange::Promote(id) => self.voters.iter().any(|p| p.id == *id),
            ReplicaChange::Remove(id) => self.removed.contains(id),
        }
    }
    #[cfg(feature = "logging")]
    pub(crate) fn completed(&self, change: &ReplicaChange) -> bool {
        self.contains_change(change)
            && (!matches!(change, ReplicaChange::Promote(_))
                || (self.membership_confirmation_index >= self.index
                    && self.membership_confirmed > self.voters.len() / 2
                    && self.membership_confirmed <= self.voters.len()))
    }
    pub fn validate_change(&self, change: &ReplicaChange) -> Result<()> {
        let mut change = change.clone();
        change.normalize()?;
        let mut members = self.voters.iter().chain(&self.learners);
        match &change {
            ReplicaChange::AddLearner { id, raft, endpoint } => {
                if self.removed.contains(id) {
                    return Err(invalid("removed server ID cannot be reused"));
                }
                if self.voters.len() + self.learners.len() + self.removed.len() >= 256 {
                    return Err(invalid(
                        "membership permits at most 256 lifetime server IDs",
                    ));
                }
                for peer in members {
                    if peer.id == *id {
                        return Err(invalid("server ID already exists"));
                    }
                    for (service, address) in
                        [("Raft", &peer.address), ("transactions", &peer.endpoint)]
                    {
                        if address == raft || address == endpoint {
                            let owner = if self.voters.len() == 1
                                && self.learners.is_empty()
                                && self.removed.is_empty()
                            {
                                "founder"
                            } else {
                                "server"
                            };
                            return Err(invalid(&format!(
                                "duplicate membership address {address} used by {owner} {} for {service}",
                                peer.id
                            )));
                        }
                    }
                }
            }
            ReplicaChange::Promote(id) if !self.learners.iter().any(|p| p.id == *id) => {
                return Err(invalid("promotion requires an existing learner"));
            }
            ReplicaChange::Remove(id) => {
                if !members.any(|p| p.id == *id) {
                    return Err(invalid("server is not a member"));
                }
                if self.voters.len() == 1 && self.voters[0].id == *id {
                    return Err(invalid("cannot remove the last voter"));
                }
            }
            _ => {}
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Request {
    pub owner: u32,
    pub group: u64,
    pub change: Option<Receipt>,
}

/// Only read-only replica queries may run concurrently with the serialized
/// membership worker. The fixed-width wire format lets the dispatcher avoid
/// decoding arbitrary change descriptors on the SRPC reactor.
pub(crate) fn is_inspection(payload: &[u8]) -> bool {
    let query = Request {
        owner: 0,
        group: 0,
        change: None,
    };
    crate::wire::encoded_size(&query).is_ok_and(|n| n == payload.len())
        && crate::wire::decode::<Request>(payload).is_ok_and(|r| r.change.is_none())
}

#[cfg(feature = "logging")]
pub(crate) fn call(
    network: &Network,
    cluster: &str,
    registry: &Registry,
    owner: u32,
    change: Option<Receipt>,
) -> Result<Report> {
    let shard = registry
        .shards
        .get(&owner)
        .ok_or_else(|| Error::new(ErrorCode::Invalid, "unknown shard"))?;
    let group = shard
        .replicas
        .as_ref()
        .ok_or_else(|| Error::new(ErrorCode::Invalid, "shard has no Raft group"))?;
    call_group(network, cluster, owner, group, change).map(|(_, report)| report)
}
#[cfg(any(feature = "logging", test))]
pub(crate) fn call_group(
    network: &dyn sto_core::protocol::contracts::Transport,
    cluster: &str,
    owner: u32,
    group: &ReplicaSet,
    change: Option<Receipt>,
) -> Result<(String, Report)> {
    let message = Message::ShardReplication {
        cluster: cluster.into(),
        payload: crate::wire::encode(&Request {
            owner,
            group: group.group,
            change,
        })?,
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    let mut last = Error::new(ErrorCode::Busy, "no replica can confirm current quorum");
    // Newest endpoints first. A cached leader bit cannot stop discovery: every
    // successful response has passed the host's fresh read barrier. Repeating a
    // change after a lost reply is safe because its durable intent and index CAS
    // are checked again at the receiver.
    for endpoint in group.endpoints.iter().rev() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match network.call(
            endpoint,
            message.clone(),
            remaining.min(Duration::from_secs(3)),
        ) {
            Ok(Reply::Migration { status: 0, payload }) => {
                let report: Report = crate::wire::decode(&payload)?;
                if report.group != group.group {
                    return Err(Error::new(ErrorCode::Invalid, "replica group changed"));
                }
                return Ok((endpoint.clone(), report));
            }
            Ok(Reply::Error(e)) | Err(e) => last = e,
            _ => last = Error::new(ErrorCode::Transport, "invalid replication reply"),
        }
    }
    Err(last)
}

#[cfg(feature = "logging")]
#[derive(Serialize, Deserialize)]
pub(crate) enum Dispatch {
    Refused,
    Proposed,
}

/// Send to exactly the leader that passed preflight. A refusal from one
/// endpoint says nothing about a timed-out request at a different endpoint.
#[cfg(feature = "logging")]
pub(crate) fn dispatch(
    network: &dyn sto_core::protocol::contracts::Transport,
    cluster: &str,
    endpoint: &str,
    group: u64,
    receipt: Receipt,
) -> Result<Dispatch> {
    let message = Message::ShardReplication {
        cluster: cluster.into(),
        payload: crate::wire::encode(&Request {
            owner: receipt.request.action.owner(),
            group,
            change: Some(receipt),
        })?,
    };
    match network.call(endpoint, message, Duration::from_secs(3))? {
        Reply::Migration { status: 0, payload } => crate::wire::decode(&payload),
        Reply::Error(error) => Err(error),
        _ => Err(Error::new(ErrorCode::Unknown, "missing promotion reply")),
    }
}

/// The ordinary status path is always local. Run discovery challenges on
/// a bounded worker so a slow quorum never blocks the network reactor.
pub(crate) fn confirm_leader(
    store: &crate::storage::Store,
    owner: u32,
    group: u64,
    term: u64,
    timeout_ms: u32,
) -> Reply {
    #[cfg(feature = "logging")]
    {
        let eligible = |s: &ReplicaStatus| {
            s.owner == owner
                && s.group == Some(group)
                && s.term == term
                && s.leader
                && s.healthy
                && s.durable_receipts
        };
        let refused = || {
            Reply::Error(Error::new(
                ErrorCode::RouteChanged,
                "replica cannot confirm current leadership",
            ))
        };
        let Some(_guard) = store.journal_owner.try_read() else {
            return refused();
        };
        if timeout_ms == 0 || !eligible(&store.replica_status()) {
            return refused();
        }
        let timeout = Duration::from_millis(u64::from(timeout_ms.min(500)));
        let barrier = if let Some(host) = store.raft.get() {
            host.read_barrier(term, timeout)
        } else if let Some(host) = store.local.get().and_then(|log| log.local_host()) {
            host.read_barrier(term, timeout)
        } else {
            return refused();
        };
        let Ok(barrier) = barrier else {
            return refused();
        };
        // Read the directory before the final membership check. If another
        // configuration committed while copying it, require a new barrier.
        let status = store.replica_status();
        if eligible(&status)
            && store.log.ready()
            && store
                .raft_status()
                .is_some_and(|current| covers(group, barrier, &current))
        {
            Reply::LeaderConfirmed(status)
        } else {
            refused()
        }
    }
    #[cfg(not(feature = "logging"))]
    {
        let _ = (store, owner, group, term, timeout_ms);
        Reply::Error(invalid("leadership requires a durable log"))
    }
}

#[cfg(feature = "logging")]
fn covers(group: u64, barrier: raft_host::Position, status: &raft_host::Status) -> bool {
    // A second membership can commit in the same term between ReadIndex
    // and this observation. It needs its own quorum before we report it.
    status.group == group
        && status.is_leader
        && status.term == barrier.term
        && status.healthy()
        && status.committed.index >= barrier.index
        && status.membership.index <= barrier.index
}

#[cfg(feature = "logging")]
fn report_after_barrier(
    group: u64,
    barrier: raft_host::Position,
    status: raft_host::Status,
) -> Result<Report> {
    if !covers(group, barrier, &status) {
        return Err(Error::new(ErrorCode::Busy, "replica authority changed"));
    }
    Ok(report(status))
}

#[cfg(feature = "logging")]
pub(crate) fn report(status: raft_host::Status) -> Report {
    let m = status.membership;
    Report {
        group: status.group,
        membership_confirmed: status.membership_confirmed,
        membership_confirmation_index: status.membership_confirmation_index,
        index: m.index,
        promotion: status.promotion.into(),
        learner_status: status.learners.into_iter().map(Into::into).collect(),
        voters: m
            .voters
            .into_iter()
            .map(|p| Peer {
                id: p.id,
                address: p.address,
                endpoint: p.endpoint,
            })
            .collect(),
        learners: m
            .learners
            .into_iter()
            .map(|p| Peer {
                id: p.id,
                address: p.address,
                endpoint: p.endpoint,
            })
            .collect(),
        removed: m.removed,
    }
}

pub(crate) fn handle(
    store: &crate::storage::Store,
    network: &Network,
    cluster: &str,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let membership = store
        .membership
        .get()
        .ok_or_else(|| Error::new(ErrorCode::Invalid, "unmanaged shard"))?;
    if cluster != membership.connection.cluster {
        return Err(Error::new(ErrorCode::Invalid, "foreign replica request"));
    }
    let request: Request = crate::wire::decode(payload)?;
    if request.owner != store.owner
        || store.log.replica_status(store.owner).group != Some(request.group)
    {
        return Err(Error::new(
            ErrorCode::Invalid,
            "replica request identity mismatch",
        ));
    }
    #[cfg(feature = "logging")]
    {
        let host = store
            .raft
            .get()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "Raft is not configured"))?;
        let inspect = || -> Result<Report> {
            let term = host.status().term;
            let barrier = host
                .read_barrier(term, Duration::from_secs(1))
                .map_err(|e| Error::new(ErrorCode::Busy, e.to_string()))?;
            report_after_barrier(request.group, barrier, host.status())
        };
        let first = request
            .change
            .as_ref()
            .is_some_and(|r| r.promotion == Promotion::Dispatching);
        let old = match inspect() {
            Ok(report) => report,
            Err(_) if first => return crate::wire::encode(&Dispatch::Refused),
            Err(error) => return Err(error),
        };
        if let Some(sent) = &request.change {
            let change = &sent.request;
            // A caller cannot bypass the manager's durable, serialized intent.
            let registry = membership.connection.read_registry(network)?;
            let receipt = registry
                .receipts
                .get(&(change.client, change.sequence))
                .ok_or_else(|| Error::new(ErrorCode::Invalid, "replica intent is not durable"))?;
            if !receipt.authorizes(sent) {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "replica intent differs or is complete",
                ));
            }
            let crate::manager::registry::Action::Replica {
                id,
                expected_index,
                change: desired,
            } = &change.action
            else {
                return Err(Error::new(ErrorCode::Invalid, "not a replica intent"));
            };
            if *id != store.owner {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "replica intent owner differs",
                ));
            }
            if old.index > *expected_index && old.contains_change(desired) {
                if first {
                    return crate::wire::encode(&Dispatch::Proposed);
                }
                return crate::wire::encode(&old);
            }
            if old.index != *expected_index {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "Raft membership changed outside manager intent",
                ));
            }
            let desired = match desired {
                ReplicaChange::AddLearner { id, raft, endpoint } => {
                    raft_host::MembershipChange::AddLearner(raft_host::Peer {
                        id: *id,
                        address: raft.clone(),
                        endpoint: endpoint.clone(),
                    })
                }
                ReplicaChange::Promote(id) => raft_host::MembershipChange::Promote(*id),
                ReplicaChange::Remove(id) => raft_host::MembershipChange::Remove(*id),
            };
            // Issue one attempt only. A lost reply closes withdrawal, even
            // when the host is still persisting the entry at the deadline.
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            let admission = host.change_membership_before(
                host.status().term,
                *expected_index,
                desired,
                deadline,
            );
            if first {
                // Only a definitive pre-append refusal permits withdrawal
                // again. Losing the admission reply is an unknown outcome.
                return match admission {
                    Ok(_) => crate::wire::encode(&Dispatch::Proposed),
                    Err(raft_host::AdmissionError::Unknown) => Err(Error::new(
                        ErrorCode::Unknown,
                        "promotion admission reply lost",
                    )),
                    Err(_) => crate::wire::encode(&Dispatch::Refused),
                };
            }
            let proposal = admission.map_err(admission_error)?;
            if proposal.wait_until(deadline) != raft_host::ProposalStatus::Applied {
                return Err(Error::new(
                    ErrorCode::Busy,
                    "replica change pending; query same receipt",
                ));
            }
        }
        crate::wire::encode(&inspect()?)
    }
    #[cfg(not(feature = "logging"))]
    {
        let _ = network;
        Err(Error::new(
            ErrorCode::Invalid,
            "replication requires a durable log",
        ))
    }
}

/// For an embedded group the committed membership is also the transaction
/// directory. Control hosts have no transaction endpoints to advertise.
#[cfg(feature = "logging")]
pub(crate) fn local_replicas(store: &crate::storage::Store) -> Option<ReplicaSet> {
    let status = store.raft.get().map(raft_host::Host::status)
        .or_else(|| store.local.get()?.status().ok())?;
    let endpoints: Vec<_> = status.membership.voters.into_iter()
        .chain(status.membership.learners)
        .map(|p| p.endpoint)
        .collect();
    if endpoints.is_empty() || endpoints.iter().any(String::is_empty) {
        return None;
    }
    Some(ReplicaSet { group: status.group, endpoints })
}

/// Frozen transaction descriptors remain immutable. Recovery adds the current
/// same-owner endpoints from the manager or committed embedded directory.
pub(crate) fn recovery_endpoints(
    store: &crate::storage::Store,
    owner: u32,
    saved: &[String],
) -> Vec<String> {
    let mut endpoints = saved.to_vec();
    let live = if let Some(membership) = store.membership.get() {
        membership.snapshot().shards.get(&owner).map(|shard| {
            shard.replicas.as_ref()
                .map_or_else(|| vec![shard.endpoint.clone()], |r| r.endpoints.clone())
        })
    } else {
        #[cfg(feature = "logging")]
        if owner == store.owner {
            local_replicas(store).map(|r| r.endpoints)
        } else {
            None
        }
        #[cfg(not(feature = "logging"))]
        None
    };
    for endpoint in live.into_iter().flatten() {
        if !endpoints.contains(&endpoint) {
            endpoints.push(endpoint);
        }
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "logging")]
    #[test]
    fn replica_read_rejects_a_config_that_crossed_its_barrier() {
        let barrier = raft_host::Position { term: 3, index: 12 };
        let mut status = raft_host::Status {
            group: 7,
            term: barrier.term,
            is_leader: true,
            committed: barrier,
            ..Default::default()
        };
        status.membership.index = 12;
        assert_eq!(
            report_after_barrier(8, barrier, status.clone())
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        assert_eq!(
            report_after_barrier(7, barrier, status.clone())
                .unwrap()
                .index,
            12
        );
        // A new configuration won in this same term before the status clone.
        status.committed.index = 13;
        status.membership.index = 13;
        assert_eq!(
            report_after_barrier(7, barrier, status.clone())
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        // An observation from before the barrier isn't authoritative either.
        status.committed.index = 11;
        status.membership.index = 11;
        assert_eq!(
            report_after_barrier(7, barrier, status).unwrap_err().code,
            ErrorCode::Busy
        );
    }

    #[cfg(feature = "logging")]
    #[test]
    fn retry_waits_for_a_new_majority_even_after_local_promotion() {
        let pos = raft_host::Position { term: 3, index: 12 };
        let mut status = raft_host::Status {
            group: 7,
            term: pos.term,
            is_leader: true,
            committed: pos,
            membership_confirmed: 1,
            membership_confirmation_index: pos.index + 1,
            ..Default::default()
        };
        status.membership.index = pos.index;
        status.membership.voters = (1..=3)
            .map(|id| raft_host::Peer {
                id,
                address: format!("127.0.0.1:{id}"),
                endpoint: format!("127.0.0.1:{}", id + 10),
            })
            .collect();
        let mut report = report_after_barrier(7, pos, status).unwrap();
        assert_eq!(report.membership_confirmation_index, pos.index + 1);
        let change = ReplicaChange::Promote(3);
        assert!(report.contains_change(&change));
        assert!(!report.completed(&change));
        report.membership_confirmed = 2;
        assert!(report.completed(&change));
        assert_eq!(report.voters[2].endpoint, "127.0.0.1:13");
        report.membership_confirmed = 4;
        assert!(!report.completed(&change));
        report.membership_confirmed = 2;
        report.membership_confirmation_index = pos.index - 1;
        assert!(!report.completed(&change));
    }

    #[test]
    fn manager_rejects_permanent_errors_before_reserving_a_change() {
        let mut report = Report {
            group: 7,
            index: 9,
            membership_confirmed: 1,
            membership_confirmation_index: 9,
            voters: vec![Peer {
                id: 1,
                address: "127.0.0.1:8001".into(),
                endpoint: "127.0.0.1:9001".into(),
            }],
            learners: vec![],
            removed: vec![2],
            promotion: Default::default(),
            learner_status: vec![],
        };
        // A caller can query the normalized report with its original request,
        // even after the learner became a voter. Both addresses must match.
        let recorded = |port: &str| ReplicaChange::AddLearner {
            id: 1,
            raft: "127.0.0.1:08001".into(),
            endpoint: format!("127.0.0.1:{port}"),
        };
        assert!(report.contains_change(&recorded("09001")));
        assert!(!report.contains_change(&recorded("09002")));
        let add = |id, raft: &str| ReplicaChange::AddLearner {
            id,
            raft: raft.into(),
            endpoint: "127.0.0.1:9003".into(),
        };
        let refused = |report: &Report, change: ReplicaChange, reason: &str| {
            let error = report.validate_change(&change).unwrap_err();
            assert_eq!(error.code, ErrorCode::Invalid);
            assert!(error.message.contains(reason), "{error:?}");
        };
        refused(&report, add(3, "127.0.0.1:09001"), "address");
        refused(&report, add(3, "127.0.0.1:09003"), "address");
        refused(&report, add(3, "node:9004"), "IPv4");
        refused(&report, add(3, "[::1]:9004"), "IPv4");
        refused(&report, add(2, "127.0.0.1:8002"), "removed");
        refused(&report, ReplicaChange::Promote(3), "learner");
        refused(&report, ReplicaChange::Remove(1), "voter");
        report.removed = (2..=255).collect();
        report.validate_change(&add(256, "127.0.0.1:8002")).unwrap();
        report.removed.push(256);
        refused(&report, add(257, "127.0.0.1:8002"), "256");
    }

    #[test]
    fn only_well_formed_replica_reads_bypass_the_change_queue() {
        use crate::manager::registry::{Action, Change};
        let mut query = Request {
            owner: u32::MAX,
            group: u64::MAX,
            change: None,
        };
        let read = crate::wire::encode(&query).unwrap();
        assert!(is_inspection(&read));
        assert!(!is_inspection(&read[..read.len() - 1]));
        query.change = Some(Receipt {
            version: 5,
            complete: false,
            promotion: crate::manager::registry::Promotion::Dispatching,
            quorum: None,
            request: Change {
            client: 1,
            sequence: 2,
            expected_version: 3,
            action: Action::Replica {
                id: query.owner,
                expected_index: 7,
                change: ReplicaChange::Promote(9),
            },
            },
        });
        let change = crate::wire::encode(&query).unwrap();
        assert!(!is_inspection(&change));
        assert!(!is_inspection(&change[..read.len()]));
    }

    #[test]
    fn promotion_limits_default_per_field_and_preserve_exact_mode() {
        let limits: PromotionLimits = serde_json::from_str(r#"{"max_bytes":0}"#).unwrap();
        assert_eq!(
            limits,
            PromotionLimits {
                max_entries: 5_000,
                max_bytes: 0
            }
        );
        assert_eq!(PromotionLimits::default().max_bytes, 2 << 20);
        assert!(serde_json::from_str::<PromotionLimits>(r#"{"max_entries":-1}"#).is_err());
        assert!(serde_json::from_str::<PromotionLimits>(r#"{"max_byte":5}"#).is_err());
        #[cfg(feature = "logging")]
        {
            assert_eq!(
                PromotionLimits::default(),
                raft_host::PromotionLimits::default().into()
            );
            assert_eq!(
                PromotionLimits::from(raft_host::PromotionLimits::from(limits)),
                limits
            );
        }
    }

    struct Peers(parking_lot::Mutex<Vec<String>>);
    impl sto_core::protocol::contracts::Transport for Peers {
        fn call(&self, endpoint: &str, message: Message, _: Duration) -> Result<Reply> {
            self.0.lock().push(endpoint.into());
            assert!(matches!(message, Message::ShardReplication { .. }));
            if endpoint == "stale" {
                return Ok(Reply::Error(Error::new(ErrorCode::Busy, "lost quorum")));
            }
            Ok(Reply::Migration {
                status: 0,
                payload: crate::wire::encode(&Report {
                    group: 7,
                    index: 42,
                    membership_confirmed: 1,
                    membership_confirmation_index: 42,
                    voters: vec![Peer {
                        id: 2,
                        address: "raft-current".into(),
                        endpoint: "current".into(),
                    }],
                    learners: vec![],
                    removed: vec![1],
                    promotion: PromotionLimits::default(),
                    learner_status: vec![],
                })?,
            })
        }
    }
    #[test]
    fn unavailable_old_leader_does_not_block_current_quorum_discovery() {
        let peers = Peers(Default::default());
        let (endpoint, report) = call_group(
            &peers,
            "cluster",
            0,
            &ReplicaSet {
                group: 7,
                endpoints: vec!["current".into(), "stale".into()],
            },
            None,
        )
        .unwrap();
        assert_eq!(endpoint, "current");
        assert_eq!(report.index, 42);
        assert_eq!(*peers.0.lock(), vec!["stale", "current"]);
    }
}
