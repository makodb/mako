//! Embedded replica observations and controls share the KV node owner.
use super::*;

impl RuntimeBackend {
    /// Test-only Raft partition that preserves frontend and client threads.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn test_set_replica_isolated(&self, isolated: bool) -> Result<()> {
        self.shared.node.test_set_replica_isolated(isolated).map_err(convert)
    }
    /// Local observation, including healthy followers. This contacts no quorum.
    pub fn replica_status(&self) -> Result<ReplicaStatus> {
        let observed = self
            .shared
            .node
            .store
            .log
            .replica_status(self.shared.config.owner);
        let healthy = self.shared.node.health().is_ok();
        let serving = healthy && observed.leader && self.shared.node.store.log.ready();
        let Some(status) = self.shared.node.raft_status() else {
            return Ok(ReplicaStatus {
                term: observed.term,
                healthy,
                serving,
                ..ReplicaStatus::default()
            });
        };
        Ok(ReplicaStatus {
            group_id: observed.group,
            replica_id: self.shared.config.replication.as_ref().map(|r| r.id),
            leader_id: status.leader,
            term: status.term,
            healthy: healthy && status.failure.is_none(),
            serving: serving && status.is_leader,
            committed_index: status.committed.index,
            applied_index: status.applied.index,
            membership_index: status.membership.index,
            voters: status.membership.voters.iter().map(|p| p.id).collect(),
            learners: status.membership.learners.iter().map(|p| p.id).collect(),
            removed: status.membership.removed,
        })
    }
    /// Check a fresh quorum and applied prefix. Later transactions still fence
    /// their own admission and proposals against leadership changes.
    pub fn check_authority(&self, timeout: Duration) -> Result<ReplicaStatus> {
        let term = self.shared.node.check_authority(timeout).map_err(convert)?;
        let status = self.replica_status()?;
        if !status.serving || status.term != term {
            return Err(Error::new(ErrorKind::TryAgain, "replica authority changed"));
        }
        Ok(status)
    }
    /// Compare the original term and membership index before admission. An
    /// Incomplete result requires inspecting membership before retrying.
    pub fn change_membership(
        &self,
        term: u64,
        index: u64,
        change: MembershipChange,
        timeout: Duration,
    ) -> Result<ReplicaStatus> {
        use mako_runtime::replication::ReplicaChange;
        let change = match change {
            MembershipChange::AddLearner(id) => {
                // The complete routing directory must be installed on every
                // application replica before adding a new voting member.
                let peer = self
                    .shared
                    .replica_peers
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or_else(|| {
                        Error::invalid("learner must be in the configured endpoint directory")
                    })?;
                ReplicaChange::AddLearner {
                    id,
                    raft: peer.raft_address.clone(),
                    endpoint: peer.transaction_address.clone(),
                }
            }
            MembershipChange::Promote(id) => ReplicaChange::Promote(id),
            MembershipChange::Remove(id) => ReplicaChange::Remove(id),
        };
        self.shared
            .node
            .change_embedded_membership(term, index, change, timeout)
            .map_err(|e| {
                if e.code == w::ErrorCode::Unknown {
                    Error::new(ErrorKind::Incomplete, e.message)
                } else {
                    convert(e)
                }
            })?;
        self.replica_status()
    }
}

pub(super) fn validate_directory(config: &Config, peers: &[ReplicaPeer]) -> Result<()> {
    if peers.is_empty() {
        return Ok(());
    }
    let invalid = || Error::invalid("replica directory disagrees with runtime configuration");
    if config.manager.is_some() || config.migration {
        return Err(invalid());
    }
    let replica = config.replication.as_ref().ok_or_else(invalid)?;
    crate::ReplicationOptions {
        group_id: replica.group,
        replica_id: replica.id,
        peers: peers.to_vec(),
        initial_voters: replica.peers.iter().map(|p| p.id).collect(),
    }
    .validate()?;
    let local = peers
        .iter()
        .find(|p| p.id == replica.id)
        .expect("validated local replica");
    let group = config
        .replica_groups
        .get(&config.owner)
        .ok_or_else(invalid)?;
    let endpoints: std::collections::BTreeSet<_> = peers
        .iter()
        .map(|p| p.transaction_address.as_str())
        .collect();
    if config.listen != local.transaction_address
        || replica.listen != local.raft_address
        || replica.peers.iter().any(|p| {
            peers
                .iter()
                .find(|other| other.id == p.id)
                .is_none_or(|other| other.raft_address != p.address)
        })
        || group.group != replica.group
        || group.endpoints.len() != peers.len()
        || group
            .endpoints
            .iter()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>()
            != endpoints
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> (Config, Vec<ReplicaPeer>) {
        let config = serde_json::from_value(serde_json::json!({
            "owner":0, "nodes":1, "listen":"127.0.0.1:9201", "tables":[],
            "replication":{"group":7,"id":1,"listen":"127.0.0.1:9101", "directory":"/unused",
                "peers":[{"id":1,"address":"127.0.0.1:9101"}]},
            "replica_groups":{"0":{"group":7,"endpoints":["127.0.0.1:9201","127.0.0.1:9202"]}}
        }))
        .unwrap();
        let peers = (1..=2)
            .map(|id| ReplicaPeer {
                id,
                raft_address: format!("127.0.0.1:{}", 9100 + id),
                transaction_address: format!("127.0.0.1:{}", 9200 + id),
            })
            .collect();
        (config, peers)
    }
    #[test]
    fn replica_directory_matches_local_listeners_bootstrap_and_owner_routing() {
        let (base, peers) = config();
        validate_directory(&base, &peers).unwrap();
        validate_directory(&base, &[]).unwrap();
        for mutation in 0..7 {
            let mut config = base.clone();
            match mutation {
                0 => config.replication = None,
                1 => config.listen = "127.0.0.1:9299".into(),
                2 => config.replication.as_mut().unwrap().listen = "127.0.0.1:9199".into(),
                3 => {
                    config.replication.as_mut().unwrap().peers[0].address = "127.0.0.1:9199".into()
                }
                4 => config.replica_groups.get_mut(&0).unwrap().group = 8,
                5 => {
                    config.replica_groups.get_mut(&0).unwrap().endpoints.pop();
                }
                6 => config.migration = true,
                _ => unreachable!(),
            }
            assert_eq!(
                validate_directory(&config, &peers).unwrap_err().kind(),
                ErrorKind::InvalidArgument
            );
        }
        // The public checked constructor must reject this before attempting
        // native schema/storage setup. This fixture deliberately has no tables.
        let mut bad = base;
        bad.listen = "127.0.0.1:9299".into();
        let error = RuntimeBackend::open_config_checked_with_peers(bad, peers, |_| {
            panic!("validation must precede facade setup")
        })
        .err()
        .expect("invalid directory");
        assert!(error.to_string().contains("replica directory disagrees"));
    }
}
