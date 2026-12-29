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

impl Peer {
    pub(crate) fn normalize_learner(&mut self) -> Result<(), String> {
        self.normalize()?;
        if self.id == u16::MAX {
            return Err("replica ID 65535 is reserved".into());
        }
        if self.address.is_empty() {
            return Err("missing membership address".into());
        }
        if self.address == self.endpoint {
            return Err(format!("duplicate membership address {}", self.address));
        }
        Ok(())
    }

    fn normalize(&mut self) -> Result<(), String> {
        // A direct founder can be unpublished and control groups have no
        // transaction listener. Membership::validate checks those exceptions.
        if !self.address.is_empty() {
            self.address = crate::address::advertised(&self.address)?;
        }
        if !self.endpoint.is_empty() {
            self.endpoint = crate::address::advertised(&self.endpoint)?;
        }
        Ok(())
    }
}

impl Membership {
    pub(crate) fn bootstrap(mut voters: Vec<Peer>) -> Result<Self, String> {
        for peer in &mut voters {
            peer.normalize()?;
        }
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

    /// Compare the advertised pair with committed membership. A caller
    /// supplying only a Raft address keeps its saved transaction endpoint.
    pub(crate) fn address_change(&self, cfg: &crate::Config) -> Option<(&Peer, Peer)> {
        let saved = self.peers().find(|p| p.id == cfg.node)?;
        let mut owner = cfg.advertised()?;
        if owner.endpoint.is_empty() {
            owner.endpoint = saved.endpoint.clone();
        }
        // Inspection normalizes a copy of the caller's config. An alias of
        // the saved pair must not count as a move. Invalid input still has
        // to pass the normal open and readdress checks.
        let unchanged = owner.normalize().is_ok() && owner == *saved;
        (!unchanged).then_some((saved, owner))
    }

    pub(crate) fn original(&self, node: u16) -> bool {
        crate::membership_core::original(self.index, self.voters.len(), self.is_voter(node),
            self.learners.len(), self.removed.len())
    }

    /// No other server has ever been a member. The sole voter orders its log
    /// directly, whether or not it has changed its own addresses.
    pub(crate) fn unshared(&self, node: u16) -> bool {
        crate::membership_core::unshared(self.voters.len(), self.is_voter(node),
            self.learners.len(), self.removed.len())
    }

    /// An embedded open refuses a removal saved in this journal. An offline
    /// server may have missed the notice, so this is only a local check.
    pub fn check_open(&self, node: u16) -> Result<(), String> {
        if self.removed.contains(&node) {
            return Err(format!("server {node} was removed from this group, so this directory cannot be \
                opened again. To join again it needs an empty directory and a new server ID"));
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.voters.is_empty() {
            return Err("cannot remove the last voter".into());
        }
        if self.peers().count() + self.removed.len() > 256 {
            return Err("membership permits at most 256 lifetime server IDs".into());
        }
        let mut ids = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for peer in self.peers() {
            if peer.id == u16::MAX || !ids.insert(peer.id) {
                return Err("invalid or duplicate membership ID".into());
            }
            if self.original(peer.id) && peer.address.is_empty() && peer.endpoint.is_empty() {
                continue;
            }
            if peer.address.is_empty() {
                return Err("missing membership address".into());
            }
            // Refuse a mixture when a learner is added, not at its promotion.
            if peer.endpoint.is_empty() != self.voters[0].endpoint.is_empty() {
                return Err("either every member or none has a transaction address".into());
            }
            for address in [&peer.address, &peer.endpoint] {
                if address.is_empty() {
                    continue; // No transaction service on control-only hosts.
                }
                if crate::address::advertised(address)? != *address {
                    return Err("noncanonical membership address".into());
                }
                if !addresses.insert(address) {
                    return Err(format!("duplicate membership address {address}"));
                }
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
                let mut learner = peer.clone();
                learner.normalize()?;
                next.learners.push(learner);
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

    /// Bind a previously unadvertised sole voter exactly once, in the same
    /// committed record that first exposes its addresses to another server.
    pub(crate) fn first_learner(
        &self,
        index: u64,
        mut owner: Peer,
        learner: Peer,
    ) -> Result<Self, String> {
        owner.normalize()?;
        let saved = self.voters.first();
        if !crate::membership_core::may_bind_first(crate::membership_core::FirstBinding {
            unshared: self.unshared(owner.id),
            address: !owner.address.is_empty(),
            endpoint: !owner.endpoint.is_empty(),
            published: saved.is_some_and(|p| !p.address.is_empty()),
            unchanged: saved == Some(&owner),
        }) {
            return Err("cannot rebind a published member".into());
        }
        Self::bootstrap(vec![owner])?.change(index, &MembershipChange::AddLearner(learner))
    }

    /// New addresses for a server that is alone. Nobody else can hold the old ones.
    pub(crate) fn readdress(&self, index: u64, mut owner: Peer) -> Result<Self, String> {
        owner.normalize()?;
        if index <= self.index || owner.address.is_empty() || !self.learners.is_empty()
            || !matches!(&self.voters[..], [saved] if saved.id == owner.id && *saved != owner)
        {
            return Err("only a server that is alone can change its addresses".into());
        }
        let next = Self { index, voters: vec![owner], ..self.clone() };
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
        } else if next.voters != self.voters {
            return if self.readdress(next.index, next.voters[0].clone())? == *next {
                Ok(())
            } else {
                Err("membership record must change exactly one member".into())
            };
        } else {
            return Err("membership record does not change a member".into());
        };
        let expected = match change {
            MembershipChange::AddLearner(ref learner) if self.voters[0].address.is_empty() => {
                self.first_learner(next.index, next.voters[0].clone(), learner.clone())?
            }
            _ => self.change(next.index, &change)?,
        };
        if expected != *next {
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
            endpoint: format!("127.0.0.1:{}", 13000 + id),
        }
    }

    #[test]
    fn bootstrap_and_changes_store_only_usable_ipv4_addresses() {
        let mut original = peer(1);
        original.address = "127.0.0.1:012001".into();
        let saved = Membership::bootstrap(vec![original]).unwrap();
        assert_eq!(saved.voters, [peer(1)]);
        let mut alias = peer(1);
        alias.address = "127.0.0.1:012001".into();
        alias.endpoint = "127.0.0.1:013001".into();
        let config = crate::Config {
            node: 1,
            peers: vec![alias.clone()],
            ..Default::default()
        };
        assert!(saved.address_change(&config).is_none());
        assert_eq!(
            saved.first_learner(7, alias, peer(2)).unwrap().voters,
            saved.voters
        );
        let mut added = peer(2);
        added.endpoint = "127.0.0.1:013002".into();
        let changed = saved
            .change(7, &MembershipChange::AddLearner(added))
            .unwrap();
        assert_eq!(changed.learners, [peer(2)]);
        let mut ambiguous = changed.clone();
        ambiguous.learners[0].endpoint = "127.0.0.1:013002".into();
        assert!(
            ambiguous.validate().is_err(),
            "noncanonical durable membership"
        );
        for bad in [
            "[::1]:8",
            "host:8",
            "0.0.0.0:1",
            "239.0.0.1:2",
            "127.0.0.1:0",
        ] {
            let learner = Peer {
                address: bad.into(),
                ..peer(2)
            };
            assert!(
                saved
                    .change(7, &MembershipChange::AddLearner(learner))
                    .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn retired_servers_consume_the_lifetime_endpoint_budget() {
        let mut before = Membership::bootstrap(vec![peer(1)]).unwrap();
        before.removed = (2..=255).collect();
        let full = before.change(1, &MembershipChange::AddLearner(peer(256))).unwrap();
        let retired = full.change(2, &MembershipChange::Remove(256)).unwrap();
        for m in [&full, &retired] {
            let error = m.change(3, &MembershipChange::AddLearner(peer(257))).unwrap_err();
            assert!(error.contains("256"), "{error}");
        }
    }

    #[test]
    fn a_learner_that_could_never_be_promoted_is_refused_at_once() {
        let bare = |id| Peer { endpoint: String::new(), ..peer(id) };
        for (voter, learner) in [(bare(1), peer(2)), (peer(1), bare(2))] {
            let members = Membership::bootstrap(vec![voter]).unwrap();
            let error = members.change(1, &MembershipChange::AddLearner(learner)).unwrap_err();
            assert!(error.contains("transaction address"), "{error}");
        }
        let control = Membership::bootstrap(vec![bare(1)]).unwrap()
            .change(1, &MembershipChange::AddLearner(bare(2))).unwrap()
            .change(2, &MembershipChange::Promote(2)).unwrap();
        assert_eq!(control.voters.len(), 2);
    }

    #[test]
    fn a_founders_two_addresses_are_bound_exactly_once() {
        let blank = Peer { id: 1, address: String::new(), endpoint: String::new() };
        let before = Membership::bootstrap(vec![blank]).unwrap();
        let mut duplicate = peer(2);
        duplicate.endpoint = peer(1).address;
        assert!(before.first_learner(2, peer(1), duplicate).is_err());
        let next = before.first_learner(2, peer(1), peer(2)).unwrap();
        before.successor(&next, Position {index:2,term:1}).unwrap();
        assert!(next.first_learner(3, peer(1), peer(3)).is_err());
        let mut forged = next.change(3, &MembershipChange::AddLearner(peer(3))).unwrap();
        forged.voters[0].endpoint = peer(4).endpoint;
        assert!(next.successor(&forged, Position {index:3,term:2}).is_err());
    }

    #[test]
    fn only_a_server_that_is_alone_changes_its_addresses() {
        let moved = |id: u16| Peer { address: format!("127.0.0.1:{}", 14000 + id),
            endpoint: format!("127.0.0.1:{}", 15000 + id), ..peer(id) };
        let at = |index| Position { index, term: 2 };
        let first = Membership::bootstrap(vec![peer(1)]).unwrap();
        let next = first.readdress(4, moved(1)).unwrap();
        first.successor(&next, at(4)).unwrap();
        assert!(next.unshared(1) && !next.original(1));
        assert!(first.successor(&next, at(5)).is_err());
        assert!(next.readdress(5, moved(1)).is_err(), "an unchanged address needs no record");
        assert!(first.readdress(4, moved(2)).is_err());
        // Its first learner is told the new pair and no other.
        assert!(next.first_learner(5, peer(1), peer(2)).is_err());
        let learner = next.first_learner(5, moved(1), peer(2)).unwrap();
        next.successor(&learner, at(5)).unwrap();
        let pair = learner.change(6, &MembershipChange::Promote(2)).unwrap();
        for shared in [&learner, &pair] {
            assert!(shared.readdress(7, peer(1)).is_err());
            let mut forged = shared.clone();
            forged.index = 7;
            forged.voters[0] = peer(1);
            assert!(shared.successor(&forged, at(7)).is_err());
        }
        let survivor = pair.change(7, &MembershipChange::Remove(1)).unwrap();
        let again = survivor.readdress(8, moved(2)).unwrap();
        survivor.successor(&again, at(8)).unwrap();
        assert!(!again.unshared(2));
        assert_eq!(again.removed, [1]);
        assert!(again.check_open(2).is_ok());
        let error = again.check_open(1).unwrap_err();
        assert!(error.contains("was removed") && error.contains("empty directory"), "{error}");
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
