use crate::{Peer, Position};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A committed configuration. IDs are permanent; removed IDs cannot be reused.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Membership {
    /// Log index of the configuration, or zero for the bootstrap configuration.
    pub index: u64,
    pub voters: Vec<Peer>,
    pub learners: Vec<Peer>,
    pub removed: Vec<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "member", rename_all = "snake_case")]
pub enum MembershipChange {
    AddLearner(Peer),
    Promote(u16),
    Remove(u16),
}

impl Membership {
    pub(crate) fn bootstrap(mut voters: Vec<Peer>) -> Result<Self, String> {
        voters.sort_by_key(|p| p.id);
        let result = Self {
            voters,
            ..Self::default()
        };
        result.validate()?;
        Ok(result)
    }

    pub fn is_voter(&self, id: u16) -> bool {
        self.voters.iter().any(|p| p.id == id)
    }

    pub(crate) fn peers(&self) -> impl Iterator<Item = &Peer> {
        self.voters.iter().chain(&self.learners)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.voters.is_empty() || self.peers().count() > 1024 {
            return Err("membership requires 1..=1024 live nodes and at least one voter".into());
        }
        let mut ids = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for peer in self.peers() {
            if peer.id == u16::MAX
                || peer.address.is_empty()
                || peer.address.contains('\0')
                || peer.address.len() > 4096
                || !ids.insert(peer.id)
                || !addresses.insert(&peer.address)
            {
                return Err("invalid or duplicate membership ID/address".into());
            }
        }
        for id in &self.removed {
            if *id == u16::MAX || !ids.insert(*id) {
                return Err("invalid or reused removed ID".into());
            }
        }
        if self.voters.windows(2).any(|p| p[0].id >= p[1].id)
            || self.learners.windows(2).any(|p| p[0].id >= p[1].id)
            || self.removed.windows(2).any(|p| p[0] >= p[1])
        {
            return Err("membership IDs must be sorted".into());
        }
        Ok(())
    }

    pub(crate) fn change(&self, index: u64, change: &MembershipChange) -> Result<Self, String> {
        if index <= self.index {
            return Err("membership index must advance".into());
        }
        let mut next = self.clone();
        next.index = index;
        match change {
            MembershipChange::AddLearner(peer) => {
                if self.peers().any(|p| p.id == peer.id) || self.removed.contains(&peer.id) {
                    return Err("node ID already exists or was removed".into());
                }
                next.learners.push(peer.clone());
                next.learners.sort_by_key(|p| p.id);
            }
            MembershipChange::Promote(id) => {
                let slot = next
                    .learners
                    .iter()
                    .position(|p| p.id == *id)
                    .ok_or("promotion requires an existing learner")?;
                next.voters.push(next.learners.remove(slot));
                next.voters.sort_by_key(|p| p.id);
            }
            MembershipChange::Remove(id) => {
                if !self.peers().any(|p| p.id == *id) {
                    return Err("node is not a member".into());
                }
                next.voters.retain(|p| p.id != *id);
                next.learners.retain(|p| p.id != *id);
                next.removed.push(*id);
                next.removed.sort_unstable();
            }
        }
        next.validate()?;
        Ok(next)
    }

    /// Validate full-state records against their predecessor, including during replay.
    pub(crate) fn successor(&self, next: &Self, position: Position) -> Result<(), String> {
        next.validate()?;
        if next.index != position.index || next.index <= self.index {
            return Err("membership log position mismatch".into());
        }
        let change = if let Some(peer) = next
            .learners
            .iter()
            .find(|p| !self.peers().any(|q| q.id == p.id))
        {
            MembershipChange::AddLearner(peer.clone())
        } else if let Some(peer) = next.voters.iter().find(|p| !self.is_voter(p.id)) {
            MembershipChange::Promote(peer.id)
        } else if let Some(peer) = self.peers().find(|p| !next.peers().any(|q| q.id == p.id)) {
            MembershipChange::Remove(peer.id)
        } else {
            return Err("membership record does not change a member".into());
        };
        if self.change(next.index, &change)? != *next {
            return Err("membership record must change exactly one member".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn peer(id: u16) -> Peer {
        Peer {
            id,
            address: format!("127.0.0.1:{}", 12000 + id),
        }
    }

    #[test]
    fn changes_preserve_single_voter_overlap_and_permanent_ids() {
        let initial = Membership::bootstrap(vec![peer(1)]).unwrap();
        assert!(initial.change(1, &MembershipChange::Remove(1)).is_err());
        let learner = initial
            .change(2, &MembershipChange::AddLearner(peer(2)))
            .unwrap();
        assert_eq!(learner.voters.len(), 1);
        let promoted = learner.change(3, &MembershipChange::Promote(2)).unwrap();
        let removed = promoted.change(4, &MembershipChange::Remove(1)).unwrap();
        assert!(removed
            .change(5, &MembershipChange::AddLearner(peer(1)))
            .is_err());
        assert!(initial
            .successor(&promoted, Position { index: 3, term: 1 })
            .is_err());
        learner
            .successor(&promoted, Position { index: 3, term: 1 })
            .unwrap();
    }
}
