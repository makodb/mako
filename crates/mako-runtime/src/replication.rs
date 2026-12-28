//! Manager effects for live replica groups. Raft alone decides voter quorums.
#[cfg(feature = "logging")]
use crate::manager::registry::Registry;
use crate::{manager::registry::Change, rpc::Network, wire::*};
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "logging", test))]
use std::time::Duration;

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
            max_entries: 10_000,
            max_bytes: 16 << 20,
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
        self.store
            .raft
            .get()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "Raft is not configured"))?
            .set_promotion_limits(limits.into())
            .map_err(|e| Error::new(ErrorCode::Busy, e.to_string()))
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
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub id: u16,
    pub address: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub group: u64,
    pub index: u64,
    pub voters: Vec<Peer>,
    pub learners: Vec<Peer>,
    pub removed: Vec<u16>,
    pub promotion: PromotionLimits,
    pub learner_status: Vec<LearnerStatus>,
}
impl Report {
    pub fn contains_change(&self, change: &ReplicaChange) -> bool {
        match change {
            ReplicaChange::AddLearner { id, raft, .. } => self
                .learners
                .iter()
                .chain(&self.voters)
                .any(|p| p.id == *id && p.address == *raft),
            ReplicaChange::Promote(id) => self.voters.iter().any(|p| p.id == *id),
            ReplicaChange::Remove(id) => self.removed.contains(id),
        }
    }
    pub fn validate_change(&self, change: &ReplicaChange) -> Result<()> {
        let invalid = || Error::new(ErrorCode::Invalid, "invalid replica transition");
        match change {
            ReplicaChange::AddLearner { id, raft, endpoint } => {
                if self.voters.len() + self.learners.len() >= 1024
                    || *id == u16::MAX
                    || self.removed.contains(id)
                    || self
                        .voters
                        .iter()
                        .chain(&self.learners)
                        .any(|p| p.id == *id || p.address == *raft)
                    || !crate::manager::registry::valid_endpoint(raft)
                    || raft == endpoint
                {
                    return Err(invalid());
                }
            }
            ReplicaChange::Promote(id) if !self.learners.iter().any(|p| p.id == *id) => {
                return Err(invalid())
            }
            ReplicaChange::Remove(id)
                if !self.learners.iter().any(|p| p.id == *id)
                    && !(self.voters.len() > 1 && self.voters.iter().any(|p| p.id == *id)) =>
            {
                return Err(invalid())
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
    pub change: Option<Change>,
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
    change: Option<Change>,
) -> Result<Report> {
    let shard = registry
        .shards
        .get(&owner)
        .ok_or_else(|| Error::new(ErrorCode::Invalid, "unknown shard"))?;
    let group = shard
        .replicas
        .as_ref()
        .ok_or_else(|| Error::new(ErrorCode::Invalid, "shard has no Raft group"))?;
    call_group(network, cluster, owner, group, change)
}
#[cfg(any(feature = "logging", test))]
fn call_group(
    network: &dyn sto_core::protocol::contracts::Transport,
    cluster: &str,
    owner: u32,
    group: &ReplicaSet,
    change: Option<Change>,
) -> Result<Report> {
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
                return Ok(report);
            }
            Ok(Reply::Error(e)) | Err(e) => last = e,
            _ => last = Error::new(ErrorCode::Transport, "invalid replication reply"),
        }
    }
    Err(last)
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
            host.read_barrier(term, Duration::from_secs(1))
                .map_err(|e| Error::new(ErrorCode::Busy, e.to_string()))?;
            let status = host.status();
            if !status.is_leader || status.term != term || status.failure.is_some() {
                return Err(Error::new(ErrorCode::Busy, "replica authority changed"));
            }
            let m = status.membership;
            Ok(Report {
                group: request.group,
                index: m.index,
                promotion: status.promotion.into(),
                learner_status: status.learners.into_iter().map(Into::into).collect(),
                voters: m
                    .voters
                    .into_iter()
                    .map(|p| Peer {
                        id: p.id,
                        address: p.address,
                    })
                    .collect(),
                learners: m
                    .learners
                    .into_iter()
                    .map(|p| Peer {
                        id: p.id,
                        address: p.address,
                    })
                    .collect(),
                removed: m.removed,
            })
        };
        let old = inspect()?;
        if let Some(change) = &request.change {
            // A caller cannot bypass the manager's durable, serialized intent.
            let registry = membership.connection.read_registry(network)?;
            let receipt = registry
                .receipts
                .get(&(change.client, change.sequence))
                .ok_or_else(|| Error::new(ErrorCode::Invalid, "replica intent is not durable"))?;
            if receipt.request != *change || receipt.complete {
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
                return crate::wire::encode(&old);
            }
            if old.index != *expected_index {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "Raft membership changed outside manager intent",
                ));
            }
            let desired = match desired {
                ReplicaChange::AddLearner { id, raft, .. } => {
                    raft_host::MembershipChange::AddLearner(raft_host::Peer {
                        id: *id,
                        address: raft.clone(),
                    })
                }
                ReplicaChange::Promote(id) => raft_host::MembershipChange::Promote(*id),
                ReplicaChange::Remove(id) => raft_host::MembershipChange::Remove(*id),
            };
            let proposal = host
                .change_membership_at(host.status().term, *expected_index, desired)
                .map_err(|e| Error::new(ErrorCode::Busy, e.to_string()))?;
            if proposal.wait(Duration::from_secs(1)) != raft_host::ProposalStatus::Applied {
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

/// Frozen transaction descriptors remain immutable. Recovery adds the current
/// same-owner endpoints from the manager; shard/group identities never recycle.
pub(crate) fn recovery_endpoints(
    store: &crate::storage::Store,
    owner: u32,
    saved: &[String],
) -> Vec<String> {
    let mut endpoints = saved.to_vec();
    if let Some(membership) = store.membership.get() {
        let registry = membership.snapshot();
        if let Some(shard) = registry.shards.get(&owner) {
            for endpoint in shard
                .replicas
                .as_ref()
                .map_or_else(|| vec![shard.endpoint.clone()], |r| r.endpoints.clone())
            {
                if !endpoints.contains(&endpoint) {
                    endpoints.push(endpoint);
                }
            }
        }
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_well_formed_replica_reads_bypass_the_change_queue() {
        use crate::manager::registry::Action;
        let mut query = Request {
            owner: u32::MAX,
            group: u64::MAX,
            change: None,
        };
        let read = crate::wire::encode(&query).unwrap();
        assert!(is_inspection(&read));
        assert!(!is_inspection(&read[..read.len() - 1]));
        query.change = Some(Change {
            client: 1,
            sequence: 2,
            expected_version: 3,
            action: Action::Replica {
                id: query.owner,
                expected_index: 7,
                change: ReplicaChange::Promote(9),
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
                max_entries: 10_000,
                max_bytes: 0
            }
        );
        assert_eq!(PromotionLimits::default().max_bytes, 16 << 20);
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
                    voters: vec![Peer {
                        id: 2,
                        address: "raft-current".into(),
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
        let report = call_group(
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
        assert_eq!(report.index, 42);
        assert_eq!(*peers.0.lock(), vec!["stale", "current"]);
    }
}
