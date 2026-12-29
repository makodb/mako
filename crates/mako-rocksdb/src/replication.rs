//! Embedded replication configuration and observations. Status is not a lease.
use crate::{Error, Result};
use std::{collections::{BTreeSet, BTreeMap}, net::SocketAddr, time::Duration};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicaPeer {
    pub id: u16,
    pub raft_address: String,
    pub transaction_address: String,
}

impl ReplicaPeer {
    pub(crate) fn validate(&self, addresses: &mut BTreeSet<SocketAddr>) -> Result<()> {
        let invalid = || Error::invalid("invalid embedded replica ID or socket pair");
        if self.id == u16::MAX {
            return Err(invalid());
        }
        for endpoint in [&self.raft_address, &self.transaction_address] {
            let address: SocketAddr = endpoint.parse().map_err(|_| invalid())?;
            if address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast()
                || !addresses.insert(address)
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

/// One application process owns one replica and its private data/log directory.
/// Supply a nonzero `group_id`. A sole initial voter generates its own random ID
/// at creation. A shared database journal retains the original setting for
/// restart. Use the ID in status when starting a learner. For a quorum set up
/// in one step, generate one random nonzero ID for all of its servers.
/// `peers` need only include the bootstrap voters and this server. The log
/// supplies the current membership and both addresses for each member. A server
/// that is alone saves the pair given here if it is new. Others must keep theirs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicationOptions {
    pub group_id: u64,
    pub replica_id: u16,
    pub peers: Vec<ReplicaPeer>,
    pub initial_voters: Vec<u16>,
}
impl ReplicationOptions {
    pub fn validate(&self) -> Result<()> {
        let invalid = || Error::invalid("invalid embedded replica IDs, voters or endpoints");
        if self.group_id == 0
            || self.peers.is_empty()
            || self.peers.len() > 1024
            || self.initial_voters.is_empty()
            || self.initial_voters.len() > 256
        {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for peer in &self.peers {
            if !ids.insert(peer.id) {
                return Err(invalid());
            }
            peer.validate(&mut addresses)?;
        }
        if !ids.contains(&self.replica_id)
            || self.initial_voters.iter().any(|id| !ids.contains(id))
            || self.initial_voters.iter().collect::<BTreeSet<_>>().len()
                != self.initial_voters.len()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MembershipChange {
    /// Use a planned peer from the bootstrap options.
    AddLearner(u16),
    /// Commit the addresses of a new server without editing any bootstrap options.
    AddPeer(ReplicaPeer),
    Promote(u16),
    Remove(u16),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReplicaStatus {
    /// Persistent group identity, including on an unexpanded singleton.
    pub group_id: Option<u64>,
    pub replica_id: Option<u16>,
    pub leader_id: Option<u16>,
    pub term: u64,
    pub healthy: bool,
    /// Locally observed recovered leadership; use check_authority for a quorum.
    pub serving: bool,
    pub committed_index: u64,
    pub applied_index: u64,
    pub membership_index: u64,
    /// Voters confirming the committed configuration and, on promotion,
    /// entries already sent before the switch. Zero on followers.
    pub membership_confirmed: usize,
    /// Fixed confirmation target observed on the leader. Zero on followers.
    pub membership_confirmation_index: u64,
    pub voters: Vec<u16>,
    pub learners: Vec<u16>,
    /// Observed by the current leader. Follower observations are empty.
    #[cfg(feature = "rocksdb-engine")]
    pub learner_status: Vec<crate::LearnerStatus>,
    #[cfg(feature = "rocksdb-engine")]
    pub promotion: Option<crate::PromotionLimits>,
    pub removed: Vec<u16>,
    /// Committed voters and learners. A direct founder advertises its
    /// addresses atomically with the first learner.
    pub peers: Vec<ReplicaPeer>,
    pub stalled: Option<String>,
    pub awaiting_snapshot: bool,
    pub peer_errors: BTreeMap<u16, String>,
    pub checkpoint_index: u64,
    pub checkpoint_bytes: u64,
    pub hard_log_limit_bytes: u64,
    pub retained_log_bytes: u64,
    pub applied_log_bytes: u64,
    pub checkpointing: bool,
    pub checkpoint_error: Option<String>,
    pub receiving_snapshot_index: Option<u64>,
    pub installed_snapshot_index: Option<u64>,
}
impl ReplicaStatus {
    /// Bootstrap an empty replica after its addition is committed.
    pub fn learner_options(&self, replica_id: u16) -> Result<ReplicationOptions> {
        if !self.learners.contains(&replica_id) {
            return Err(Error::invalid("replica is not a committed learner"));
        }
        let options = ReplicationOptions {
            group_id: self.group_id.ok_or_else(|| Error::invalid("no group identity"))?,
            replica_id,
            peers: self.peers.iter()
                .filter(|p| self.voters.contains(&p.id) || p.id == replica_id)
                .cloned().collect(),
            initial_voters: self.voters.clone(),
        };
        options.validate()?;
        Ok(options)
    }
    pub fn apply_lag(&self) -> u64 {
        self.committed_index.saturating_sub(self.applied_index)
    }
}

/// A bounded, caller-driven watch. No observer thread or unbounded event queue.
/// Intermediate states may coalesce. Observations never authorize a write.
pub struct ReplicaWatch<'a> {
    pub(crate) db: &'a crate::DB,
    pub(crate) last: ReplicaStatus,
}
impl ReplicaWatch<'_> {
    pub fn current(&self) -> &ReplicaStatus {
        &self.last
    }
    pub fn wait_for_change(&mut self, timeout: Duration) -> Result<Option<ReplicaStatus>> {
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::invalid("replica watch deadline overflow"))?;
        loop {
            let next = self.db.replica_status()?;
            if next != self.last {
                self.last = next.clone();
                return Ok(Some(next));
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ReplicationOptions {
        ReplicationOptions {
            group_id: 1,
            replica_id: 2,
            initial_voters: vec![1],
            peers: (1..=2)
                .map(|id| ReplicaPeer {
                    id,
                    raft_address: format!("127.0.0.1:{}", 9000 + id),
                    transaction_address: format!("127.0.0.1:{}", 9100 + id),
                })
                .collect(),
        }
    }
    #[test]
    fn learners_are_distinct_from_initial_voters_and_endpoints_are_unambiguous() {
        config().validate().unwrap();
        let mut c = config();
        c.initial_voters.push(3);
        assert!(c.validate().is_err());
        let mut c = config();
        c.initial_voters.push(1);
        assert!(c.validate().is_err());
        let mut c = config();
        c.replica_id = 3;
        assert!(c.validate().is_err());
        let mut c = config();
        c.peers[1].raft_address = c.peers[0].transaction_address.clone();
        assert!(c.validate().is_err());
        for address in ["0.0.0.0:1000", "127.0.0.1:0", "224.0.0.1:1000", "bad"] {
            let mut c = config();
            c.peers[0].raft_address = address.into();
            assert!(c.validate().is_err());
        }
    }
}
