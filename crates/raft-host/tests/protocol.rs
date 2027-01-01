//! Real SRPC sockets, existing raft-core elections and shared RocksDB log.
//! Run inside Docker: cargo test --manifest-path crates/Cargo.toml -p raft-host --test protocol -- --test-threads=1
use parking_lot::Mutex;
use raft_host::MembershipChange;
use raft_host::{AdmissionError, Config, Host, Peer, Position, ProposalStatus, StateMachine};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[cfg(feature = "test-hooks")]
#[path = "protocol/promotion.rs"]
mod promotion;

static NEXT: AtomicU64 = AtomicU64::new(0);

#[path = "support/retention.rs"]
mod retention;

// A paused link or log write must not change the sender in tests of one
// specific term or log prefix. The peer still handles Appends and votes.
#[cfg(feature = "test-hooks")]
fn keep_follower(peer: &Host) {
    peer.defer_election(Instant::now() + Duration::from_secs(30), false)
        .unwrap();
}

fn resume_followers(hosts: &[Option<Host>], leader: usize) {
    for (i, host) in hosts.iter().enumerate() {
        if let Some(h) = host.as_ref().filter(|_| i != leader) {
            h.defer_election(Instant::now(), false).unwrap();
        }
    }
}

fn change(host: &Host, request: MembershipChange) -> raft_host::Proposal {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match host.change_membership(host.status().term, request.clone()) {
            Ok(proposal) => return proposal,
            Err(AdmissionError::MembershipPending | AdmissionError::LearnerNotCaughtUp(_)) => {
                assert!(
                    Instant::now() < deadline,
                    "membership admission timed out: {:?}",
                    host.status()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("membership admission: {error:?}; {:?}", host.status()),
        }
    }
}

#[test]
fn invalid_or_conflicting_advertisements_never_create_the_journal() {
    let root = Directory::new();
    let machine = Machine::open(root.0.join("rows"));
    let members = peers(2);
    let reject = |cfg: Config, reason: &str| {
        let journal = cfg.directory.clone();
        let error = Host::start(cfg, machine.clone())
            .err()
            .expect("invalid addresses");
        assert!(error.to_string().contains(reason), "{error}");
        assert!(
            !journal.exists(),
            "created journal on invalid configuration"
        );
    };
    let cfg = config(&root.0, 612, 2, &members, true);
    for (bad, reason) in [
        ("host:8000", "IPv4"),
        ("[::1]:8000", "IPv4"),
        ("0.0.0.0:8000", "wildcard"),
        ("239.1.2.3:8000", "multicast"),
        ("127.0.0.1:0", "nonzero"),
        (&format!("127.0.0.1:{}1", "0".repeat(512)), "too long"),
    ] {
        let mut invalid = cfg.clone();
        invalid.peers[0].address = bad.into();
        reject(invalid, reason);
    }
    let mut alias = cfg.clone();
    alias.peers[1].address = members[0].address.replace(':', ":0");
    reject(alias, "duplicate");
    let mut learner = cfg.clone();
    learner.peers.truncate(1);
    learner.address = members[0].address.replace(':', ":0");
    reject(learner, "duplicate");
    let mut missing = cfg.clone();
    for peer in &mut missing.peers {
        peer.endpoint = format!("127.0.0.1:{}", 8000 + peer.id);
    }
    reject(missing, "transaction address");
    let mut conflict = cfg;
    conflict.address = members[0].address.clone();
    reject(conflict, "conflicting");
}

#[test]
fn idle_heartbeats_renew_contact_and_unsuccessful_campaigns_do_not() {
    let root = Directory::new();
    let members = peers(3);
    let mut hosts = (1..=3)
        .map(|id| {
            Some(
                Host::start(
                    config(&root.0, 613, id, &members, true),
                    Machine::open(root.0.join(format!("rows-{id}"))),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    // Finish the election and its durable no-op before timing idle contact.
    let current = leader(&hosts);
    until(|| {
        hosts.iter().flatten().all(|h| {
            let s = h.status();
            s.applied.term == s.term && s.healthy() && s.contact_age_ms.is_some()
        })
    });
    std::thread::sleep(Duration::from_millis(1200));
    for host in hosts.iter().flatten() {
        let status = host.status();
        assert!(
            status.healthy() && status.contact_age_ms.is_some_and(|ms| ms < 900),
            "{status:?}"
        );
    }
    let survivor = (current + 1) % hosts.len();
    let alone = hosts[survivor].take().unwrap();
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
    until(|| alone.status().contact_expired);
    let status = alone.status();
    assert!(!status.healthy());
    assert!(status.contact_age_ms.is_some_and(|ms| ms >= 900));
    assert!(status.stalled.as_deref().unwrap().contains("leader"));
    alone.shutdown();
}

#[test]
fn a_sole_voter_allocates_its_own_group_and_reopens_with_its_original_config() {
    let members = peers(1);
    let create = || {
        let root = Directory::new();
        let machine = Machine::open(root.0.join("rows"));
        let mut cfg = config(&root.0, 611, 1, &members, true);
        let host = Host::start(cfg.clone(), machine.clone()).unwrap();
        let group = host.status().group;
        assert_ne!(group, 0);
        assert_ne!(group, cfg.group);
        host.shutdown();
        cfg.create = false;
        for id in [cfg.group, group] {
            cfg.group = id;
            let host = Host::start(cfg.clone(), machine.clone()).unwrap();
            assert_eq!(host.status().group, group);
            host.shutdown();
        }
        cfg.group = if group == 612 { 613 } else { 612 };
        assert!(Host::start(cfg, machine).is_err());
        group
    };
    assert_ne!(create(), create());
}

#[test]
fn a_joiner_or_several_initial_voters_need_an_assigned_group() {
    let members = peers(2);
    for joining in [false, true] {
        let root = Directory::new();
        let mut cfg = config(&root.0, 0, 2, &members, true);
        if joining {
            cfg.peers.truncate(1);
        }
        let machine = Machine::open(root.0.join("rows"));
        let error = Host::start(cfg, machine).err().expect("unassigned group");
        assert!(error.to_string().contains("group ID"), "{error}");
    }
}

#[test]
fn a_listener_behind_a_port_mapping_survives_restart() {
    let root = Directory::new();
    // TEST-NET-1 is never a local address, so binding it must fail.
    let advertised = Peer {
        id: 1,
        address: "192.0.2.1:7000".into(),
        endpoint: String::new(),
    };
    let machine = Machine::open(root.0.join("app-1"));
    for create in [true, false] {
        let mut cfg = config(&root.0, 611, 1, std::slice::from_ref(&advertised), create);
        cfg.listen = mako_test_ports::address();
        let host = Host::start(cfg, machine.clone()).unwrap();
        until(|| host.status().is_leader);
        assert_eq!(host.status().membership.voters, std::slice::from_ref(&advertised));
        host.shutdown();
    }
}

#[test]
fn wildcard_listener_installs_first_snapshot_at_its_advertised_address() {
    let root = Directory::new();
    let members = peers(2);
    let first = Host::start(
        config(&root.0, 611, 1, &members[..1], true),
        Machine::open(root.0.join("app-1")),
    )
    .unwrap();
    until(|| first.status().is_leader);
    let added = change(&first, MembershipChange::AddLearner(members[1].clone()));
    assert_eq!(added.wait(Duration::from_secs(10)), ProposalStatus::Applied);
    let mut cfg = config(&root.0, first.status().group, 2, &members, true);
    cfg.peers.truncate(1);
    cfg.address = members[1].address.clone();
    cfg.listen = cfg.address.replace("127.0.0.1", "0.0.0.0");
    let second = Host::start(cfg, Machine::open(root.0.join("app-2"))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while second.status().awaiting_snapshot && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let installed = second.status();
    assert!(
        !installed.awaiting_snapshot && installed.applied.index >= added.position.index,
        "{installed:?}, source {:?}",
        first.status()
    );
    assert_eq!(installed.membership, first.status().membership);
}

#[test]
fn live_membership_growth_shrink_snapshot_and_restart() {
    let root = Directory::new();
    let all = peers(4);
    let seeds = all[..3].to_vec();
    let machines = (1..=4)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, 401, n, &seeds, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let leader_index = leader(&hosts);
    let host = hosts[leader_index].as_ref().unwrap().clone();
    host.read_barrier(host.status().term, Duration::from_secs(10))
        .unwrap();

    // An offline learner never raises the voting quorum or blocks writes.
    let addition = change(&host, MembershipChange::AddLearner(all[3].clone()));
    applied(&addition, &hosts);
    assert_eq!(host.status().membership.voters.len(), 3);
    assert_eq!(host.status().membership.learners.len(), 1);
    assert!(matches!(
        host.change_membership(host.status().term, MembershipChange::Promote(4)),
        Err(AdmissionError::LearnerNotCaughtUp(gap))
            if gap.id == 4 && gap.offline && gap.entries_behind > 0 && gap.bytes_behind > 0
    ));
    let write = host
        .propose(host.status().term, b"before-join".to_vec())
        .unwrap();
    applied(&write, &hosts);
    host.checkpoint().unwrap();

    // Join from empty storage with voter seeds that exclude the joining node.
    let mut joining = config(&root.0, 401, 4, &all, true);
    joining.peers = seeds.clone();
    hosts.push(Some(Host::start(joining, machines[3].clone()).unwrap()));
    let promotion = change(&host, MembershipChange::Promote(4));
    applied(&promotion, &hosts);
    until(|| {
        hosts
            .iter()
            .flatten()
            .all(|h| h.status().membership.voters.len() == 4)
    });
    assert_eq!(machines[3].bytes(), b"before-join");
    assert!(!hosts[3].as_ref().unwrap().status().is_leader);

    // Remove an original follower and continue using the smaller quorum.
    let removed = (0..3).find(|i| *i != leader_index).unwrap();
    let removal = change(&host, MembershipChange::Remove(removed as u16 + 1));
    applied(&removal, &hosts);
    until(|| {
        hosts[removed]
            .as_ref()
            .unwrap()
            .status()
            .membership
            .removed
            .contains(&(removed as u16 + 1))
    });
    assert!(!hosts[removed].as_ref().unwrap().status().is_leader);
    hosts[removed].take().unwrap().shutdown();
    assert!(matches!(
        host.change_membership(
            host.status().term,
            MembershipChange::AddLearner(all[removed].clone())
        ),
        Err(AdmissionError::InvalidMembership(_))
    ));
    let write = host
        .propose(host.status().term, b"-after-shrink".to_vec())
        .unwrap();
    applied(&write, &hosts);
    until(|| {
        hosts
            .iter()
            .enumerate()
            .filter(|(_, h)| h.is_some())
            .all(|(i, _)| machines[i].bytes() == b"before-join-after-shrink")
    });
    host.checkpoint().unwrap();
    let membership = host.status().membership;
    for h in hosts.iter_mut().filter_map(Option::take) {
        h.shutdown();
    }
    drop(host);

    // The original seed file remains valid even after a member was removed and
    // another was promoted. Restore both snapshot metadata and log suffixes.
    for (i, slot) in hosts.iter_mut().enumerate() {
        if i == removed {
            continue;
        }
        let mut cfg = config(&root.0, 401, i as u16 + 1, &all, false);
        cfg.peers = seeds.clone();
        *slot = Some(Host::start(cfg, machines[i].clone()).unwrap());
    }
    let elected = leader(&hosts);
    until(|| {
        hosts
            .iter()
            .flatten()
            .all(|h| h.status().membership == membership)
    });
    let host = hosts[elected].as_ref().unwrap();
    let write = host
        .propose(host.status().term, b"-recovered".to_vec())
        .unwrap();
    applied(&write, &hosts);
    for h in hosts.iter().flatten() {
        assert!(h.status().failure.is_none());
        h.shutdown();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn live_membership_new_quorum_fences_old_read_authority_and_removes_leader() {
    let root = Directory::new();
    let all = peers(2);
    let machines = (1..=2)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let first = Host::start(
        config(&root.0, 402, 1, &all[..1], true),
        machines[0].clone(),
    )
    .unwrap();
    let mut joining = config(&root.0, first.status().group, 2, &all, true);
    joining.peers = all[..1].to_vec();
    let second = Host::start(joining, machines[1].clone()).unwrap();
    let hosts = vec![Some(first.clone()), Some(second.clone())];
    until(|| first.status().is_leader);
    first
        .read_barrier(first.status().term, Duration::from_secs(10))
        .unwrap();
    let learner = change(&first, MembershipChange::AddLearner(all[1].clone()));
    applied(&learner, &hosts);
    // A nonvoter remains unable to campaign even after its election timeout.
    until(|| second.status().applied.index >= learner.position.index);
    assert!(second.campaign().is_err());
    assert!(first.peer_status(Duration::from_secs(1)).unwrap().is_empty());
    assert!(!first
        .peers_applied(learner.position.index, 1, Duration::from_secs(1))
        .unwrap());
    assert_eq!(first.status().applied_bytes_since_checkpoint, 0);
    std::thread::sleep(Duration::from_millis(650));
    assert!(!second.status().is_leader);
    let old_term = first.status().term;
    first
        .read_barrier(old_term, Duration::from_secs(10))
        .unwrap();
    until(|| first.status().learners.iter().any(|p| p.id == 2 && p.ready));
    second.set_isolated(true);
    let promotion = change(&first, MembershipChange::Promote(2));
    until(|| first.status().applied == promotion.position);
    assert!(promotion.is_committed());
    assert_eq!(
        promotion.wait(Duration::from_millis(100)),
        ProposalStatus::Committed
    );
    assert_eq!(first.status().membership.voters.len(), 2);
    assert!(first
        .read_barrier(old_term, Duration::from_millis(120))
        .is_err());
    let write = first.propose(old_term, b"new-quorum".to_vec()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !write.is_committed(),
        "learner must not leave cached quorum authority"
    );
    // Keep this leader through its own removal. Let the surviving voter
    // campaign immediately afterwards, even if the notice is still in flight.
    keep_follower(&second);
    second.set_isolated(false);
    applied(&promotion, &hosts);
    applied(&write, &hosts);
    until(|| second.status().membership.voters.len() == 2);
    until(|| {
        first
            .peers_applied(write.position.index, 1, Duration::from_secs(1))
            .unwrap()
    });
    let removal = change(&first, MembershipChange::Remove(1));
    applied(&removal, &hosts);
    second.defer_election(Instant::now(), false).unwrap();
    until(|| second.status().is_leader);
    assert!(!first.status().is_leader);
    assert_eq!(second.status().membership, first.status().membership);
    assert_eq!(second.status().membership.index, removal.position.index);
    let write = second
        .propose(second.status().term, b"-one-left".to_vec())
        .unwrap();
    applied(&write, &hosts);
    assert_eq!(machines[1].bytes(), b"new-quorum-one-left");
    assert!(matches!(
        second.change_membership(second.status().term, MembershipChange::Remove(2)),
        Err(AdmissionError::InvalidMembership(_))
    ));
    first.shutdown();
    second.shutdown();
}

#[cfg(feature = "test-hooks")]
#[test]
fn a_lost_final_notice_is_recovered_from_a_retired_voters_committed_prefix() {
    let root = Directory::new();
    let voters = peers(2);
    let open = |i: usize, create| {
        Host::start(
            config(&root.0, 414, i as u16 + 1, &voters, create),
            Machine::open(root.0.join(format!("app-{i}"))),
        )
        .unwrap()
    };
    let hosts = [Some(open(0, true)), Some(open(1, true))];
    let old = leader(&hosts);
    let departing = hosts[old].as_ref().unwrap();
    let survivor = hosts[1 - old].as_ref().unwrap();
    let term = departing.status().term;
    let before = departing
        .read_barrier(term, Duration::from_secs(10))
        .unwrap();
    until(|| survivor.status().applied == before);
    keep_follower(survivor);
    let lost = Arc::new(AtomicBool::new(false));
    let dropped = lost.clone();
    departing.set_replication_hook(move |_, _, rpc, reply| {
        if !reply
            && matches!(rpc, raft_host::ReplicationRpc::Append { commit, .. }
            if commit > before.index)
        {
            dropped.store(true, Ordering::Release);
            return false;
        }
        true
    });
    let removal = change(departing, MembershipChange::Remove(old as u16 + 1));
    applied(&removal, &hosts);
    until(|| lost.load(Ordering::Acquire));
    let after = departing.status().membership;
    assert_eq!(after.index, removal.position.index);
    assert_eq!(after.voters, vec![voters[1 - old].clone()]);
    assert!(!departing.status().is_leader);
    assert_eq!(survivor.status().committed, before);
    assert_eq!(survivor.status().membership.voters, voters);

    // The saved removal alone cannot authorize changing quorum. Even after
    // a checkpoint and restart the departing host can report the decision.
    assert_eq!(departing.checkpoint().unwrap(), removal.position);
    departing.shutdown();
    survivor.defer_election(Instant::now(), false).unwrap();
    survivor.campaign().unwrap();
    until(|| survivor.status().term > term);
    assert!(!survivor.status().is_leader);
    assert_eq!(survivor.status().committed, before);
    let retired = open(old, false);
    until(|| survivor.status().is_leader);
    assert_eq!(retired.status().term, term, "retired peer voted");
    assert_eq!(survivor.status().membership, after);
    assert!(survivor.status().term >= term + 2, "old campaign won");
    let write = survivor
        .propose(survivor.status().term, b"survivor".to_vec())
        .unwrap();
    applied(&write, &hosts);
    retired.shutdown();
    survivor.shutdown();
    let reopened = open(1 - old, false);
    assert_eq!(reopened.status().membership, after);
    assert_eq!(reopened.status().applied, write.position);
    reopened.shutdown();
}

#[cfg(feature = "test-hooks")]
#[test]
fn live_membership_serializes_pending_changes_across_leader_failure() {
    let root = Directory::new();
    let all = peers(4);
    let machines = (1..=4)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, 403, n, &all[..3], true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let old = leader(&hosts);
    let old_host = hosts[old].as_ref().unwrap().clone();
    old_host
        .read_barrier(old_host.status().term, Duration::from_secs(10))
        .unwrap();
    old_host.set_isolated(true);
    let uncommitted = change(&old_host, MembershipChange::AddLearner(all[3].clone()));
    assert!(matches!(
        old_host.change_membership(
            old_host.status().term,
            MembershipChange::Remove((old + 1) as u16)
        ),
        Err(AdmissionError::MembershipPending)
    ));
    assert!(!uncommitted.is_committed());
    until(|| {
        hosts
            .iter()
            .enumerate()
            .any(|(i, h)| i != old && h.as_ref().unwrap().status().is_leader)
    });
    let elected = hosts
        .iter()
        .enumerate()
        .find(|(i, h)| *i != old && h.as_ref().unwrap().status().is_leader)
        .unwrap()
        .0;
    let host = hosts[elected].as_ref().unwrap().clone();
    host.read_barrier(host.status().term, Duration::from_secs(10))
        .unwrap();
    assert!(host.status().membership.learners.is_empty());
    let addition = change(&host, MembershipChange::AddLearner(all[3].clone()));
    applied(&addition, &hosts);
    old_host.set_isolated(false);
    until(|| old_host.status().membership == host.status().membership);
    until(|| uncommitted.status() == ProposalStatus::Discarded);

    // A committed learner survives another leader loss and resumes catch-up.
    hosts[elected].take().unwrap().shutdown();
    let elected = leader(&hosts);
    let host = hosts[elected].as_ref().unwrap().clone();
    let mut joining = config(&root.0, 403, 4, &all, true);
    joining.peers = all[..3].to_vec();
    hosts.push(Some(Host::start(joining, machines[3].clone()).unwrap()));
    let promotion = change(&host, MembershipChange::Promote(4));
    applied(&promotion, &hosts);
    let write = host
        .propose(host.status().term, b"failover".to_vec())
        .unwrap();
    applied(&write, &hosts);
    until(|| machines[3].bytes() == b"failover");
    for h in hosts.iter().flatten() {
        h.shutdown();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn live_membership_removal_requires_the_old_quorum_and_survives_removed_restart() {
    let root = Directory::new();
    let all = peers(2);
    let machines = (1..=2)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=2)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, 404, n, &all, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    // Hold the old roles only until the removal is durable. The restarted
    // peer below must abstain without any election holdoff.
    let elected = retention::defer_other_voter(&hosts);
    let removed = 1 - elected;
    let host = hosts[elected].as_ref().unwrap();
    host.read_barrier(host.status().term, Duration::from_secs(10))
        .unwrap();
    hosts[removed].as_ref().unwrap().set_isolated(true);
    let change = change(host, MembershipChange::Remove(removed as u16 + 1));
    std::thread::sleep(Duration::from_millis(150));
    assert!(!change.is_committed());
    assert_eq!(host.status().membership.voters.len(), 2);
    hosts[removed].as_ref().unwrap().set_isolated(false);
    applied(&change, &hosts);
    until(|| {
        hosts[removed]
            .as_ref()
            .unwrap()
            .status()
            .membership
            .removed
            .contains(&(removed as u16 + 1))
    });
    hosts[removed].take().unwrap().shutdown();
    hosts[removed] = Some(
        Host::start(
            config(&root.0, 404, removed as u16 + 1, &all, false),
            machines[removed].clone(),
        )
        .unwrap(),
    );
    let term = hosts[removed].as_ref().unwrap().status().term;
    std::thread::sleep(Duration::from_millis(700));
    let status = hosts[removed].as_ref().unwrap().status();
    assert_eq!(status.term, term, "removed node campaigned after restart");
    assert!(!status.is_leader);
    assert!(matches!(
        hosts[removed]
            .as_ref()
            .unwrap()
            .change_membership(term, MembershipChange::Promote(removed as u16 + 1)),
        Err(AdmissionError::NotLeader { .. })
    ));
    for h in hosts.iter().flatten() {
        h.shutdown();
    }
}

#[test]
fn removed_leader_restarts_with_its_saved_vote_intact() {
    let root = Directory::new();
    let all = peers(2);
    let machines = (1..=2)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=2)
        .map(|n| Some(Host::start(config(&root.0, 412, n, &all, true),
            machines[n as usize - 1].clone()).unwrap()))
        .collect::<Vec<_>>();
    let elected = leader(&hosts);
    let host = hosts[elected].as_ref().unwrap();
    host.read_barrier(host.status().term, Duration::from_secs(10)).unwrap();
    let term = host.status().term;
    let write = host.propose(term, b"before-self-removal".to_vec()).unwrap();
    applied(&write, &hosts);
    let removal = change(host, MembershipChange::Remove(elected as u16 + 1));
    applied(&removal, &hosts);
    until(|| hosts.iter().flatten().all(|h| h.status().membership.removed.contains(&(elected as u16 + 1))));
    for h in hosts.iter_mut().filter_map(Option::take) { h.shutdown(); }

    // No new term can reach the retired leader. Its saved vote still names
    // itself, while its recovered committed voter set contains only the peer.
    let restarted = Host::start(config(&root.0, 412, elected as u16 + 1, &all, false),
        machines[elected].clone()).unwrap();
    assert_eq!(restarted.status().term, term);
    assert!(!restarted.status().is_leader);
    assert!(!restarted.status().membership.is_voter(elected as u16 + 1));
    assert_eq!(machines[elected].bytes(), b"before-self-removal");
    restarted.shutdown();
}

#[test]
fn live_membership_grows_to_five_during_writes_and_new_nodes_elect() {
    use raft_host::{HostError, Proposal, Status};
    use std::sync::mpsc;

    // Unadmitted replicas cannot identify the leader yet. Use the most
    // recent leader that has applied an entry from its own term. The term
    // and membership index fence each actual admission in the owner loop.
    fn active(hosts: &[Option<Host>]) -> Option<(&Host, Status)> {
        hosts
            .iter()
            .flatten()
            .filter_map(|h| {
                let s = h.status();
                assert!(s.failure.is_none(), "{s:?}");
                (s.is_leader && s.applied.term == s.term).then_some((h, s))
            })
            .max_by_key(|(_, s)| s.term)
    }

    enum Request {
        Write(u8),
        Change(MembershipChange),
    }

    struct Attempt {
        proposal: Proposal,
        previous: u64,
        origin: u16,
    }

    fn admit(hosts: &[Option<Host>], request: &Request, deadline: Instant) -> Attempt {
        loop {
            assert!(
                Instant::now() < deadline,
                "no admission from current leader"
            );
            if let Some((host, s)) = active(hosts) {
                let previous = s.membership.index;
                let result = match request {
                    Request::Write(byte) => host.propose(s.term, vec![*byte]),
                    Request::Change(c) => host.change_membership_at(s.term, previous, c.clone()),
                };
                match result {
                    Ok(proposal) => {
                        return Attempt {
                            proposal,
                            previous,
                            origin: s.node,
                        }
                    }
                    Err(AdmissionError::NotLeader { .. }) => {}
                    Err(
                        AdmissionError::MembershipPending | AdmissionError::LearnerNotCaughtUp(_),
                    ) if matches!(request, Request::Change(_)) => {}
                    Err(error) => panic!("admission: {error:?}, {s:?}"),
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn finish(hosts: &[Option<Host>], request: Request, mut attempt: Attempt) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let p = &attempt.proposal;
            let status = p.status();
            let mut retry = false;
            match (&status, &request) {
                (ProposalStatus::Applied, _) => return,
                (ProposalStatus::Discarded, _) => retry = true,
                (ProposalStatus::StorageFailed(error), _) => {
                    panic!("proposal {:?}: {error}", p.position)
                }
                (ProposalStatus::Unknown, Request::Change(change)) => {
                    // Promotion confirmation is leader-local. No other changes
                    // run concurrently. After applying its own no-op, a later
                    // leader still on the prior configuration rules out the
                    // old proposal. Otherwise require both local application
                    // and confirmation by a majority of the new voters.
                    if let Some((_, s)) = active(hosts).filter(|(_, s)| s.term > p.position.term) {
                        retry = s.membership.index == attempt.previous;
                        if !retry {
                            assert_eq!(s.membership.index, p.position.index);
                            assert!(match change {
                                MembershipChange::AddLearner(peer) =>
                                    s.membership.learners.contains(peer),
                                MembershipChange::Promote(id) => s.membership.is_voter(*id),
                                MembershipChange::Remove(id) => s.membership.removed.contains(id),
                            });
                            let origin = hosts[attempt.origin as usize - 1]
                                .as_ref()
                                .unwrap()
                                .status();
                            if origin.membership == s.membership
                                && origin.applied.index >= p.position.index
                                && s.membership_confirmed > s.membership.voters.len() / 2
                                && s.membership_confirmation_index >= p.position.index
                            {
                                return;
                            }
                        }
                    }
                }
                // Unknown data writes may yet apply. Never resubmit them.
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "unresolved {:?}: {status:?}",
                p.position
            );
            if retry {
                assert!(!p.is_committed());
                attempt = admit(hosts, &request, deadline);
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    let root = Directory::new();
    let all = peers(5);
    let machines = (1..=5)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let host = Host::start(
        config(&root.0, 405, 1, &all[..1], true),
        machines[0].clone(),
    )
    .unwrap();
    let mut hosts = vec![Some(host.clone())];
    for n in 2..=5 {
        let mut cfg = config(&root.0, host.status().group, n, &all, true);
        cfg.peers = all[..1].to_vec();
        hosts.push(Some(
            Host::start(cfg, machines[n as usize - 1].clone()).unwrap(),
        ));
    }
    until(|| host.status().is_leader);
    host.read_barrier(host.status().term, Duration::from_secs(10))
        .unwrap();
    let execute = |hosts: &[Option<Host>], request| {
        let attempt = admit(hosts, &request, Instant::now() + Duration::from_secs(15));
        finish(hosts, request, attempt);
    };
    let writes = std::thread::scope(|scope| {
        let (done, stop) = mpsc::channel::<()>();
        let nodes = &hosts;
        let writer = scope.spawn(move || {
            let mut writes = Vec::new();
            while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let deadline = Instant::now() + Duration::from_secs(10);
                writes.push(admit(nodes, &Request::Write(42), deadline));
                std::thread::sleep(Duration::from_millis(10));
            }
            writes
        });
        for peer in &all[1..] {
            execute(
                nodes,
                Request::Change(MembershipChange::AddLearner(peer.clone())),
            );
            execute(nodes, Request::Change(MembershipChange::Promote(peer.id)));
        }
        drop(done);
        writer.join().unwrap()
    });
    assert!(!writes.is_empty());
    let count = writes.len();
    for write in writes {
        finish(&hosts, Request::Write(42), write);
    }
    until(|| {
        hosts
            .iter()
            .flatten()
            .all(|h| h.status().membership.voters == all)
    });
    until(|| machines.iter().all(|m| m.bytes() == vec![42; count]));
    let (old, term) = agreed_leader(&hosts);
    hosts[0].take().unwrap().shutdown();
    hosts[1].take().unwrap().shutdown();
    // A new node may already have won during growth. Still require the
    // three survivors to win an election without either founder.
    if let Some(host) = &hosts[old] {
        match host.step_down(term, Instant::now()) {
            Ok(()) | Err(HostError::NotLeader) => {}
            Err(e) => panic!("step down before survivor election: {e:?}"),
        }
    }
    let (elected, new_term) = agreed_leader(&hosts);
    assert!(elected >= 2);
    assert!(new_term > term);
    execute(&hosts, Request::Write(99));
    execute(&hosts, Request::Change(MembershipChange::Remove(1)));
    execute(&hosts, Request::Change(MembershipChange::Remove(2)));
    let mut expected = vec![42; count];
    expected.push(99);
    until(|| {
        hosts
            .iter()
            .flatten()
            .all(|h| h.status().membership.voters == all[2..])
    });
    until(|| machines[2..].iter().all(|m| m.bytes() == expected));
    for h in hosts.iter().flatten() {
        h.shutdown();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn live_membership_promoted_node_can_help_elect_before_learning_its_promotion() {
    let root = Directory::new();
    let all = peers(3);
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            let mut cfg = config(&root.0, 406, n, &all, true);
            cfg.peers = all[..2].to_vec();
            Some(Host::start(cfg, machines[n as usize - 1].clone()).unwrap())
        })
        .collect::<Vec<_>>();
    let old = retention::defer_other_voter(&hosts[..2]);
    let host = hosts[old].as_ref().unwrap().clone();
    let addition = change(&host, MembershipChange::AddLearner(all[2].clone()));
    applied(&addition, &hosts);
    until(|| hosts[2].as_ref().unwrap().status().applied.index >= addition.position.index);
    // Local application can precede receipt of the catch-up acknowledgement.
    until(|| {
        host.status()
            .learners
            .iter()
            .any(|p| p.id == 3 && p.ready && p.matched >= addition.position.index)
    });
    hosts[2].as_ref().unwrap().set_isolated(true);
    let promotion = change(&host, MembershipChange::Promote(3));
    applied(&promotion, &hosts);
    let survivor = 1 - old;
    until(|| {
        hosts[survivor]
            .as_ref()
            .unwrap()
            .status()
            .membership
            .voters
            .len()
            == 3
    });
    assert_eq!(
        hosts[2].as_ref().unwrap().status().membership.voters.len(),
        2
    );
    hosts[old].take().unwrap().shutdown();
    resume_followers(&hosts[..2], old);
    hosts[2].as_ref().unwrap().set_isolated(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !hosts[survivor].as_ref().unwrap().status().is_leader {
        assert!(
            Instant::now() < deadline,
            "promotion stranded a surviving quorum"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let survivor = hosts[survivor].as_ref().unwrap();
    let write = survivor
        .propose(survivor.status().term, b"promotion-failover".to_vec())
        .unwrap();
    applied(&write, &hosts);
    until(|| machines[2].bytes() == b"promotion-failover");
    for h in hosts.iter().flatten() {
        h.shutdown();
    }
}
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "raft-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(feature = "test-hooks")]
type PositionHook = Box<dyn FnOnce(Position) + Send>;

/// An actual durable append state machine used only by the protocol tests.
/// Position plus content are published by a synced atomic rename.
struct Machine {
    path: PathBuf,
    state: Mutex<(Position, Vec<u8>)>,
    fail: AtomicBool,
    block_apply: AtomicBool,
    pause_checkpoint: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    #[cfg(feature = "test-hooks")]
    pause_retirement: Mutex<Option<PositionHook>>,
    #[cfg(feature = "test-hooks")]
    pause_reference: Mutex<Option<PositionHook>>,
    #[cfg(feature = "test-hooks")]
    pause_apply_reply: Mutex<Option<PositionHook>>,
    pause_seal: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    fail_seal: AtomicBool,
    seal_started: Mutex<Option<std::sync::mpsc::Sender<Instant>>>,
    pause_validation: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}
impl Machine {
    fn open(path: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&path).unwrap();
        let state = if path.join("state").exists() {
            read_state(&path.join("state")).unwrap()
        } else {
            (Position::default(), Vec::new())
        };
        Arc::new(Self {
            path,
            state: Mutex::new(state),
            fail: AtomicBool::new(false),
            block_apply: AtomicBool::new(false),
            pause_checkpoint: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            pause_retirement: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            pause_reference: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            pause_apply_reply: Mutex::new(None),
            pause_seal: Mutex::new(None),
            fail_seal: AtomicBool::new(false),
            seal_started: Mutex::new(None),
            pause_validation: Mutex::new(None),
        })
    }
    fn bytes(&self) -> Vec<u8> {
        self.state.lock().1.clone()
    }
    fn save(&self, position: Position, bytes: &[u8]) -> Result<(), String> {
        let mut file = File::create(self.path.join("state.next")).map_err(err)?;
        file.write_all(&position.index.to_le_bytes())
            .and_then(|_| file.write_all(&position.term.to_le_bytes()))
            .and_then(|_| file.write_all(bytes))
            .and_then(|_| file.sync_all())
            .map_err(err)?;
        fs::rename(self.path.join("state.next"), self.path.join("state")).map_err(err)?;
        File::open(&self.path)
            .and_then(|f| f.sync_all())
            .map_err(err)
    }
}
fn read_state(path: &Path) -> Result<(Position, Vec<u8>), String> {
    let mut file = File::open(path).map_err(err)?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header).map_err(err)?;
    let position = Position {
        index: u64::from_le_bytes(header[..8].try_into().unwrap()),
        term: u64::from_le_bytes(header[8..].try_into().unwrap()),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(err)?;
    Ok((position, bytes))
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
impl StateMachine for Machine {
    #[cfg(feature = "test-hooks")]
    fn before_checkpoint_reference(&self, position: Position) {
        if let Some(pause) = self.pause_reference.lock().take() {
            pause(position);
        }
    }
    #[cfg(feature = "test-hooks")]
    fn before_retire_checkpoint(&self, position: Position) {
        if let Some(pause) = self.pause_retirement.lock().take() {
            pause(position);
        }
    }
    fn applied_position(&self) -> Result<Position, String> {
        Ok(self.state.lock().0)
    }
    fn apply(&self, position: Position, command: Option<&[u8]>) -> Result<(), String> {
        while self.block_apply.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err("injected durable application I/O failure".into());
        }
        let mut state = self.state.lock();
        if position.index != state.0.index + 1 {
            return Err("noncontiguous application".into());
        }
        let mut bytes = state.1.clone();
        if let Some(command) = command {
            bytes.extend_from_slice(command);
        }
        self.save(position, &bytes)?;
        *state = (position, bytes);
        drop(state);
        #[cfg(feature = "test-hooks")]
        if let Some(pause) = self.pause_apply_reply.lock().take() {
            pause(position);
        }
        Ok(())
    }
    fn create_checkpoint(&self, destination: &Path, position: Position) -> Result<(), String> {
        let pause = self.pause_checkpoint.lock().take();
        if let Some(receiver) = pause {
            receiver
                .recv_timeout(Duration::from_secs(20))
                .map_err(err)?;
        }
        let state = self.state.lock();
        if state.0 != position {
            return Err("inexact checkpoint cut".into());
        }
        fs::create_dir(destination).map_err(err)?;
        fs::copy(self.path.join("state"), destination.join("state")).map_err(err)?;
        // A large immutable native file exercises transfer beyond one frame.
        if self.path.join("large-file").exists() {
            fs::copy(self.path.join("large-file"), destination.join("large-file")).map_err(err)?;
        }
        Ok(())
    }
    fn seal_checkpoint(&self, _: &Path, _: Position, _: [u8; 32]) -> Result<(), String> {
        if let Some(tx) = self.seal_started.lock().as_ref() {
            let _ = tx.send(Instant::now());
        }
        let pause = self.pause_seal.lock().take();
        if let Some(receiver) = pause {
            receiver.recv_timeout(Duration::from_secs(20)).map_err(err)?;
        }
        if self.fail_seal.load(Ordering::SeqCst) {
            return Err("injected checkpoint seal failure".into());
        }
        Ok(())
    }
    fn validate_checkpoint(&self, directory: &Path, position: Position) -> Result<(), String> {
        let pause = self.pause_validation.lock().take();
        if let Some(receiver) = pause {
            receiver.recv_timeout(Duration::from_secs(20)).map_err(err)?;
        }
        if read_state(&directory.join("state"))?.0 != position {
            return Err("checkpoint position mismatch".into());
        }
        Ok(())
    }
    fn publish_checkpoint(&self, directory: &Path, position: Position) -> Result<(), String> {
        let (_, bytes) = read_state(&directory.join("state"))?;
        let mut state = self.state.lock();
        self.save(position, &bytes)?;
        if directory.join("large-file").exists() {
            fs::copy(directory.join("large-file"), self.path.join("large-file")).map_err(err)?;
        }
        *state = (position, bytes);
        Ok(())
    }
}
fn config(root: &Path, group: u64, n: u16, peers: &[Peer], create: bool) -> Config {
    Config {
        group,
        node: n,
        listen: peers[n as usize - 1].address.clone(),
        peers: peers.to_vec(),
        directory: root.join(format!("raft-{n}")),
        create,
        election_timeout: Duration::from_millis(300),
        heartbeat_interval: Duration::from_millis(30),
        rpc_timeout: Duration::from_millis(200),
        snapshot_chunk_bytes: 256 << 10,
        ..Config::default()
    }
}
fn peers(n: u16) -> Vec<Peer> {
    (1..=n)
        .map(|id| Peer {
            id,
            address: mako_test_ports::address(),
            endpoint: String::new(),
        })
        .collect()
}
fn until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !predicate() {
        assert!(Instant::now() < deadline, "protocol wait expired");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn current_leader(hosts: &[Option<Host>]) -> Option<(usize, u64)> {
    let statuses = hosts
        .iter()
        .map(|host| host.as_ref().map(Host::status))
        .collect::<Vec<_>>();
    statuses.iter().enumerate().find_map(|(index, status)| {
        let status = status.as_ref()?;
        let id = index as u16 + 1;
        (status.is_leader
            && statuses.iter().flatten().all(|peer| {
                peer.failure.is_none() && peer.term == status.term && peer.leader == Some(id)
            }))
        .then_some((index, status.term))
    })
}
fn agreed_leader(hosts: &[Option<Host>]) -> (usize, u64) {
    let mut result = None;
    until(|| {
        result = current_leader(hosts);
        result.is_some()
    });
    result.unwrap()
}
fn leader(hosts: &[Option<Host>]) -> usize {
    agreed_leader(hosts).0
}

/// `wait` reports stepdown uncertainty immediately; uncertainty is not a final
/// decision and never authorizes replaying these append-only test commands.
fn applied(proposal: &raft_host::Proposal, hosts: &[Option<Host>]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match proposal.status() {
            ProposalStatus::Applied => return,
            ProposalStatus::Discarded | ProposalStatus::StorageFailed(_) => {
                panic!("proposal {:?}: {:?}", proposal.position, proposal.status())
            }
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "proposal {:?} unresolved: {:?}; replicas: {:?}",
            proposal.position,
            proposal.status(),
            hosts
                .iter()
                .map(|h| h.as_ref().map(Host::status))
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn manual_elections_preserve_quorum_rules_and_frozen_voting() {
    let root = Directory::new();
    let members = peers(3);
    let hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, 9531, n, &members, true),
                    Machine::open(root.0.join(format!("app-{n}"))),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let first = leader(&hosts);
    let old = hosts[first].as_ref().unwrap();
    let frozen = hosts[(first + 1) % 3].as_ref().unwrap();
    let term = old.status().term;
    old.read_barrier(term, Duration::from_secs(10)).unwrap();
    let until_time = Instant::now() + Duration::from_secs(30);
    assert!(old.step_down(term + 1, until_time).is_err());
    assert!(old.status().is_leader);
    frozen.defer_election(until_time, false).unwrap();
    assert!(frozen.campaign().is_err());
    old.step_down(term, until_time).unwrap();
    assert!(old.propose(term, vec![44]).is_err());
    assert!(old.campaign().is_err());
    let current = leader(&hosts);
    assert_eq!(current, (first + 2) % 3);
    let active = hosts[current].as_ref().unwrap();
    let term = active.status().term;
    let at = active.read_barrier(term, Duration::from_secs(10)).unwrap();
    until(|| old.status().applied == at && frozen.status().applied == at);
    old.defer_election(Instant::now(), true).unwrap();
    assert!(old.campaign().is_err());
    old.defer_election(Instant::now(), false).unwrap();
    old.campaign().unwrap();
    until(|| old.status().is_leader);
    assert_eq!(leader(&hosts), first);
    assert!(old.status().term > term);
    old.read_barrier(old.status().term, Duration::from_secs(10))
        .unwrap();
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn quorum_commit_noops_read_barrier_failover_and_recovery() {
    let root = Directory::new();
    let members = peers(3);
    let group = (1u64 << 48) + 23;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, group, n, &members, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let original = leader(&hosts);
    let host = hosts[original].as_ref().unwrap();
    let term = host.status().term;
    let barrier = host.read_barrier(term, Duration::from_secs(10)).unwrap();
    assert_eq!(barrier.term, term);
    let proposals = (0..12u8)
        .map(|v| host.propose(term, vec![v]).unwrap())
        .collect::<Vec<_>>();
    for proposal in &proposals {
        applied(proposal, &hosts);
    }
    until(|| {
        machines
            .iter()
            .all(|m| m.bytes() == (0..12u8).collect::<Vec<_>>())
    });
    let before = hosts[original].as_ref().unwrap().status().applied.index;
    until(|| {
        let reports = host.peer_status(Duration::from_millis(500)).unwrap();
        reports.len() == 2
            && reports.iter().all(|r| {
                r.applied.index >= before
                    && r.committed.index >= r.applied.index
                    && r.node as usize != original + 1
            })
    });
    let current = leader(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let current_term = host.status().term;
    let second = host
        .read_barrier(current_term, Duration::from_secs(10))
        .unwrap_or_else(|error| {
            panic!(
                "second read barrier failed: {error:?}; replicas: {:?}",
                hosts
                    .iter()
                    .map(|h| h.as_ref().map(Host::status))
                    .collect::<Vec<_>>()
            )
        });
    assert!(second.index >= before);
    assert!(matches!(
        host.propose(current_term + 1, vec![90]),
        Err(AdmissionError::NotLeader { .. })
    ));
    hosts[current].take().unwrap().shutdown();
    let replacement = leader(&hosts);
    let host = hosts[replacement].as_ref().unwrap();
    let next_term = host.status().term;
    assert!(next_term > current_term);
    applied(&host.propose(next_term, vec![99]).unwrap(), &hosts);
    let reopened = Machine::open(root.0.join(format!("app-{}", current + 1)));
    hosts[current] = Some(
        Host::start(
            config(&root.0, group, current as u16 + 1, &members, false),
            reopened.clone(),
        )
        .unwrap(),
    );
    until(|| reopened.bytes() == machines[replacement].bytes());
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn application_error_fences_without_advancing_and_recovery_replays_authority() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    let cfg = config(&root.0, 55, 1, &members, true);
    let host = Host::start(cfg.clone(), machine.clone()).unwrap();
    until(|| host.status().is_leader);
    let term = host.status().term;
    host.read_barrier(term, Duration::from_secs(10)).unwrap();
    let applied = host.status().applied;
    machine.fail.store(true, Ordering::SeqCst);
    let proposal = host
        .propose(term, b"durable-before-application".to_vec())
        .unwrap();
    assert!(matches!(
        proposal.wait(Duration::from_secs(10)),
        ProposalStatus::StorageFailed(_)
    ));
    until(|| host.status().failure.is_some());
    assert_eq!(host.status().applied, applied);
    assert!(host.status().committed.index >= proposal.position.index);
    assert!(matches!(
        host.propose(term, vec![1]),
        Err(AdmissionError::Unavailable(_))
    ));
    host.shutdown();
    drop(host);
    drop(machine);
    let recovered = Machine::open(root.0.join("app"));
    let restarted = Host::start(
        Config {
            create: false,
            ..cfg
        },
        recovered.clone(),
    )
    .unwrap();
    assert_eq!(recovered.bytes(), b"durable-before-application");
    assert!(restarted.status().applied.index >= proposal.position.index);
    restarted.shutdown();
}

#[test]
fn snapshot_over_single_frame_recovers_lagging_replica_after_compaction() {
    let root = Directory::new();
    let members = peers(3);
    let group = 77;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, group, n, &members, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let current = leader(&hosts);
    let offline = (current + 1) % 3;
    hosts[offline].take().unwrap().shutdown();
    let current = retention::defer_other_voter(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let term = host.status().term;
    applied(
        &host.propose(term, b"checkpoint-row".to_vec()).unwrap(),
        &hosts,
    );
    until(|| {
        hosts
            .iter()
            .enumerate()
            .filter(|(_, h)| h.is_some())
            .all(|(i, _)| machines[i].bytes() == b"checkpoint-row")
    });
    // Every possible leader must compact the prefix. Compacting just one lets
    // a perfectly valid election bypass the entire snapshot protocol via logs.
    let block = vec![0xa7u8; 1 << 20];
    let mut cut = Position::default();
    for (index, host) in hosts
        .iter()
        .enumerate()
        .filter_map(|(i, h)| h.as_ref().map(|h| (i, h)))
    {
        let mut file = File::create(machines[index].path.join("large-file")).unwrap();
        for _ in 0..70 {
            file.write_all(&block).unwrap();
        }
        file.sync_all().unwrap();
        drop(file);
        let position = host.checkpoint().unwrap();
        assert!(position.index > 0);
        if position.index > cut.index {
            cut = position;
        }
    }
    let current = leader(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let term = host.status().term;
    applied(
        &host.propose(term, b"after-snapshot".to_vec()).unwrap(),
        &hosts,
    );
    resume_followers(&hosts, current);
    let restored = Machine::open(root.0.join(format!("app-{}", offline + 1)));
    hosts[offline] = Some(
        Host::start(
            config(&root.0, group, offline as u16 + 1, &members, false),
            restored.clone(),
        )
        .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while restored.bytes() != b"checkpoint-rowafter-snapshot"
        || hosts[offline].as_ref().unwrap().status().applied.index <= cut.index
    {
        assert!(
            Instant::now() < deadline,
            "large snapshot catchup timed out; replicas: {:?}",
            hosts
                .iter()
                .map(|h| h.as_ref().map(Host::status))
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::metadata(restored.path.join("large-file"))
            .unwrap()
            .len(),
        70 << 20
    );
    let mut file = File::open(restored.path.join("large-file")).unwrap();
    let mut received = vec![0u8; block.len()];
    for _ in 0..70 {
        file.read_exact(&mut received).unwrap();
        assert_eq!(received, block);
    }
    assert!(hosts[offline].as_ref().unwrap().status().applied.index > cut.index);
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn concurrent_fresh_reads_do_not_wait_for_periodic_heartbeat() {
    let root = Directory::new();
    let members = peers(3);
    let group = 84;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let hosts = (1..=3)
        .map(|n| {
            let mut cfg = config(&root.0, group, n, &members, true);
            cfg.heartbeat_interval = Duration::from_secs(1);
            cfg.election_timeout = Duration::from_secs(4);
            Some(Host::start(cfg, machines[n as usize - 1].clone()).unwrap())
        })
        .collect::<Vec<_>>();
    let current = leader(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let term = host.status().term;
    let initial = host.read_barrier(term, Duration::from_secs(10)).unwrap();
    // Persist the initial election on every replica outside the timed reads.
    until(|| hosts.iter().flatten().all(|h| h.status().applied == initial));
    let sequence = host.status().durable_sequence;
    // Later callers cannot join the first caller's already-launched generation.
    // Retiring those pre-admission RPCs must promptly launch a fresh quorum,
    // not leave the remaining reads waiting for the one-second periodic tick.
    for _ in 0..2 {
        let barrier = std::sync::Barrier::new(17);
        std::thread::scope(|scope| {
            let workers = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        host.read_barrier(term, Duration::from_millis(600))
                    })
                })
                .collect::<Vec<_>>();
            barrier.wait();
            for worker in workers {
                assert_eq!(worker.join().unwrap().unwrap(), initial);
            }
        });
    }
    assert_eq!(host.status().durable_sequence, sequence);
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn checkpoint_keeps_read_authority_and_defers_later_application() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    let host = Host::start(config(&root.0, 86, 1, &members, true), machine.clone()).unwrap();
    until(|| host.status().is_leader && host.status().applied.index > 0);
    let term = host.status().term;
    let timeout = Duration::from_secs(8);
    let first = host.propose(term, b"first".to_vec()).unwrap();
    assert_eq!(first.wait(timeout), ProposalStatus::Applied);
    let at = host.status().applied;
    assert_eq!(host.status().applied_bytes_since_checkpoint, 5);
    std::thread::scope(|scope| {
        let (resume, wait) = std::sync::mpsc::channel();
        *machine.pause_checkpoint.lock() = Some(wait);
        let cut = scope.spawn(|| host.checkpoint().unwrap());
        until(|| machine.pause_checkpoint.lock().is_none());
        assert!(host.status().is_leader);
        assert_eq!(host.read_barrier(term, timeout).unwrap(), at);
        let next = host.propose(term, b"second".to_vec()).unwrap();
        until(|| next.is_committed());
        assert_eq!(host.status().applied, at);
        assert!(matches!(
            host.read_barrier(term, Duration::from_millis(80)),
            Err(raft_host::HostError::Timeout)
        ));
        resume.send(()).unwrap();
        assert_eq!(cut.join().unwrap(), at);
        assert_eq!(next.wait(timeout), ProposalStatus::Applied);
        assert_eq!(host.status().checkpoint, at);
        assert_eq!(host.status().applied_bytes_since_checkpoint, 6);
    });
    host.shutdown();
    let reopened = Host::start(config(&root.0, 86, 1, &members, false), machine.clone()).unwrap();
    until(|| reopened.status().is_leader);
    assert_eq!(reopened.status().checkpoint, at);
    assert_eq!(reopened.status().applied_bytes_since_checkpoint, 6);
    assert_eq!(machine.bytes(), b"firstsecond");
    reopened.shutdown();
}

#[cfg(feature = "test-hooks")]
#[test]
fn checkpoint_reference_io_does_not_block_a_fresh_quorum() {
    let root = Directory::new();
    let members = peers(2);
    let machines = [1, 2].map(|n| Machine::open(root.0.join(format!("app-{n}"))));
    let hosts = [1, 2].map(|n| {
        let mut cfg = config(&root.0, 9532, n, &members, true);
        cfg.election_timeout = Config::default().election_timeout;
        Some(Host::start(cfg, machines[n as usize - 1].clone()).unwrap())
    });
    hosts[0].as_ref().unwrap().campaign().unwrap();
    let (i, term) = agreed_leader(&hosts);
    let leader = hosts[i].as_ref().unwrap();
    let wait = Duration::from_secs(10);
    let at = leader.read_barrier(term, wait).unwrap();
    until(|| hosts.iter().flatten().all(|h| h.status().applied == at));

    // Pause each voter in turn. A new ReadIndex needs a heartbeat sent
    // and acknowledged after the pause, even on an otherwise idle group.
    for (machine, host) in machines.iter().zip(hosts.iter().flatten()) {
        let (started, paused) = std::sync::mpsc::channel();
        let (resume, release) = std::sync::mpsc::channel();
        *machine.pause_reference.lock() = Some(Box::new(move |cut| {
            started.send(cut).unwrap();
            release.recv_timeout(wait * 2).unwrap();
        }));
        std::thread::scope(|scope| {
            let checkpoint = scope.spawn(|| host.checkpoint());
            assert_eq!(paused.recv_timeout(wait).unwrap(), at);
            let during = leader.read_barrier(term, wait);
            assert!(host.status().checkpoint.index < at.index);
            resume.send(()).unwrap();
            assert_eq!(during.unwrap(), at);
            assert_eq!(checkpoint.join().unwrap().unwrap(), at);
            assert_eq!(current_leader(&hosts), Some((i, term)));
        });
    }
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn paused_application_keeps_authority_and_resumes_at_the_next_entry() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    let host = Host::start(config(&root.0, 87, 1, &members, true), machine.clone()).unwrap();
    until(|| host.status().is_leader && host.status().applied.index > 0);
    let term = host.status().term;
    let timeout = Duration::from_secs(5);
    let first = host.propose(term, b"before".to_vec()).unwrap();
    assert_eq!(first.wait(timeout), ProposalStatus::Applied);
    let locked = host.pause_application(timeout).unwrap();
    assert_eq!(locked.position, host.status().applied);
    assert_eq!(host.read_barrier(term, timeout).unwrap(), locked.position);
    assert!(host.pause_application(timeout).is_err());
    assert!(host.checkpoint().is_err());
    let second = host.propose(term, b"after".to_vec()).unwrap();
    until(|| second.is_committed());
    assert_eq!(host.status().applied, locked.position);
    assert_eq!(machine.bytes(), b"before");
    drop(locked);
    assert_eq!(second.wait(timeout), ProposalStatus::Applied);
    assert_eq!(machine.bytes(), b"beforeafter");
    let locked = host.pause_application(timeout).unwrap();
    host.shutdown();
    drop(locked);
}

#[test]
fn single_member_fresh_quorum_waits_for_initial_current_term_application() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    machine.block_apply.store(true, Ordering::SeqCst);
    let host = Host::start(config(&root.0, 85, 1, &members, true), machine.clone()).unwrap();
    struct Resume(Arc<Machine>);
    impl Drop for Resume {
        fn drop(&mut self) {
            self.0.block_apply.store(false, Ordering::SeqCst);
        }
    }
    // Declared after Host, so an assertion unwind releases application before
    // last-handle shutdown joins its worker.
    let resume = Resume(machine.clone());
    until(|| host.status().committed.index > 0);
    let committed = host.status().committed;
    assert!(committed.term > 0);
    assert_eq!(machine.applied_position().unwrap(), Position::default());
    assert!(matches!(
        host.pause_application(Duration::from_millis(100)),
        Err(raft_host::HostError::Timeout)
    ));
    assert!(matches!(
        host.read_barrier(committed.term, Duration::from_millis(100)),
        Err(raft_host::HostError::Timeout)
    ));
    drop(resume);
    assert_eq!(
        host.read_barrier(committed.term, Duration::from_secs(3))
            .unwrap(),
        committed
    );
    assert_eq!(host.checkpoint().unwrap(), committed);
    assert!(host.status().is_leader);
    host.shutdown();
}

#[test]
fn concurrent_fresh_read_index_barriers_do_not_append_noops() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    let host = Host::start(config(&root.0, 86, 1, &members, true), machine.clone()).unwrap();
    until(|| host.status().is_leader);
    let term = host.status().term;
    let initial = host.read_barrier(term, Duration::from_secs(3)).unwrap();
    // Election still commits/applies a real no-op. Later readiness queries do
    // not create more Raft WAL or application-prefix writes.
    assert!(initial.index > 0);
    assert_eq!(machine.applied_position().unwrap(), initial);
    let sequence = host.status().durable_sequence;
    let barrier = std::sync::Barrier::new(17);
    std::thread::scope(|scope| {
        let workers = (0..16)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    host.read_barrier(term, Duration::from_secs(3))
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        for worker in workers {
            assert_eq!(worker.join().unwrap().unwrap(), initial);
        }
    });
    assert_eq!(host.status().durable_sequence, sequence);
    assert_eq!(machine.applied_position().unwrap(), initial);
    assert!(machine.bytes().is_empty());
    host.shutdown();
}

#[test]
fn dropping_last_handle_joins_workers_and_releases_durable_store() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    let host = Host::start(config(&root.0, 87, 1, &members, true), machine.clone()).unwrap();
    let clone = host.clone();
    drop(host);
    assert!(Host::start(config(&root.0, 87, 1, &members, false), machine.clone()).is_err());
    drop(clone);
    // Reopen immediately, without polling for an asynchronously detached actor.
    let reopened = Host::start(config(&root.0, 87, 1, &members, false), machine).unwrap();
    reopened.shutdown();
}

#[cfg(feature = "test-hooks")]
#[test]
fn isolated_stale_leader_cannot_commit_or_serve_reads_and_heals() {
    let root = Directory::new();
    let members = peers(3);
    let group = 106;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, group, n, &members, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let original = leader(&hosts);
    let old = hosts[original].take().unwrap();
    let old_term = old.status().term;
    old.read_barrier(old_term, Duration::from_secs(10)).unwrap();
    old.set_isolated(true);
    let uncertain = old.propose(old_term, b"must-not-apply".to_vec()).unwrap();
    let discarded = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observe = || {
        let count = discarded.clone();
        uncertain.on_discard(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
    };
    observe();
    assert_eq!(
        uncertain.wait(Duration::from_millis(250)),
        ProposalStatus::Unknown
    );
    assert_eq!(discarded.load(std::sync::atomic::Ordering::SeqCst), 0);
    let replacement = leader(&hosts);
    let current = hosts[replacement].as_ref().unwrap();
    let new_term = current.status().term;
    assert!(new_term > old_term);
    current
        .read_barrier(new_term, Duration::from_secs(10))
        .unwrap();
    applied(
        &current.propose(new_term, b"new-term".to_vec()).unwrap(),
        &hosts,
    );
    assert!(matches!(
        old.read_barrier(old_term, Duration::from_millis(250)),
        Err(raft_host::HostError::Timeout)
    ));
    assert!(old.status().committed.index < uncertain.position.index);
    assert!(!uncertain.is_committed());
    assert_eq!(machines[original].bytes(), b"");
    old.set_isolated(false);
    hosts[original] = Some(old.clone());
    until(|| {
        uncertain.status() == ProposalStatus::Discarded && machines[original].bytes() == b"new-term"
    });
    until(|| discarded.load(std::sync::atomic::Ordering::SeqCst) == 1);
    observe(); // Registration after the discard must also run exactly once.
    assert_eq!(discarded.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(matches!(
        old.propose(old_term, b"fenced".to_vec()),
        Err(AdmissionError::NotLeader { .. })
    ));
    assert!(matches!(
        old.read_barrier(old_term, Duration::from_secs(1)),
        Err(raft_host::HostError::NotLeader)
    ));
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn two_survivors_with_different_tails_elect_and_preserve_committed_prefix() {
    let root = Directory::new();
    let members = peers(3);
    let group = 107;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, group, n, &members, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let original = leader(&hosts);
    let lagging = (original + 1) % 3;
    let durable = (original + 2) % 3;
    let term = hosts[original].as_ref().unwrap().status().term;
    hosts[original]
        .as_ref()
        .unwrap()
        .read_barrier(term, Duration::from_secs(3))
        .unwrap();
    hosts[lagging].as_ref().unwrap().set_isolated(true);
    let proposal = hosts[original]
        .as_ref()
        .unwrap()
        .propose(term, b"committed".to_vec())
        .unwrap();
    applied(&proposal, &hosts);
    until(|| machines[durable].bytes() == b"committed");
    assert!(machines[lagging].bytes().is_empty());
    // The old leader is unavailable. Exactly two voters remain, only one of
    // which has the committed suffix; stale-log denials must not prevent the
    // up-to-date survivor from eventually winning a fresh campaign.
    hosts[original].take().unwrap().shutdown();
    hosts[lagging].as_ref().unwrap().set_isolated(false);
    let replacement = leader(&hosts);
    let current = hosts[replacement].as_ref().unwrap();
    let next_term = current.status().term;
    assert!(next_term > term);
    current
        .read_barrier(next_term, Duration::from_secs(3))
        .unwrap();
    until(|| machines[lagging].bytes() == b"committed");
    applied(
        &current.propose(next_term, b"-survivor".to_vec()).unwrap(),
        &hosts,
    );
    until(|| {
        [lagging, durable]
            .into_iter()
            .all(|i| machines[i].bytes() == b"committed-survivor")
    });
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn recovery_refuses_application_newer_than_raft_authority() {
    let root = Directory::new();
    let members = peers(1);
    let machine = Machine::open(root.0.join("app"));
    machine
        .save(Position { index: 1, term: 1 }, b"not-consensus")
        .unwrap();
    drop(machine);
    let machine = Machine::open(root.0.join("app"));
    assert!(Host::start(config(&root.0, 88, 1, &members, true), machine).is_err());
}

fn check_move_against_original_commit(direct: bool) {
    use raft_host::{HostError, JournalPlacement, LocalHost};
    let root = Directory::new();
    let machine = Machine::open(root.0.join("rows"));
    let mut cfg = config(&root.0, 0, 1, &peers(1), true);
    cfg.namespace = Some(5);
    cfg.listen = mako_test_ports::address();
    let open =
        |cfg, machine| LocalHost::start_singleton(cfg, machine, &JournalPlacement::Local, None);
    let before = open(cfg.clone(), machine.clone()).unwrap().status();
    cfg.create = false;
    cfg.peers[0].address = "192.0.2.1:7000".into();
    // The first position would exactly match the term and index of the move.
    // Even refusal after saving that entry would change the journal.
    for position in [
        Position {
            index: before.committed.index + 1,
            term: before.term + 1,
        },
        Position {
            index: before.committed.index + 2,
            term: before.term + 1,
        },
        Position {
            index: before.committed.index,
            term: before.term + 1,
        },
    ] {
        let path = root.0.join("unrelated");
        Machine::open(path.clone())
            .save(position, b"not-consensus")
            .unwrap();
        let unrelated = Machine::open(path);
        let result = if direct {
            open(cfg.clone(), unrelated).map(drop)
        } else {
            Host::start(cfg.clone(), unrelated).map(drop)
        };
        assert!(
            matches!(result, Err(HostError::Corruption(_))),
            "{position:?} {result:?}"
        );
        let mut saved = cfg.clone();
        saved.peers[0].address.clear(); // Observe the saved pair without moving back.
        let after = open(saved, machine.clone()).unwrap().status();
        assert_eq!(after.membership, before.membership);
        assert_eq!(after.committed, before.committed);
        assert_eq!(after.term, before.term);
        assert_eq!(after.durable_sequence, before.durable_sequence);
    }
}

#[test]
fn direct_move_checks_application_before_saving_the_address() {
    check_move_against_original_commit(true);
}

#[test]
fn raft_move_checks_application_before_saving_the_address() {
    check_move_against_original_commit(false);
}

#[test]
fn unavailable_quorum_is_unknown_not_an_abort_and_can_later_commit() {
    let root = Directory::new();
    let members = peers(3);
    let group = 101;
    let machines = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect::<Vec<_>>();
    let mut hosts = (1..=3)
        .map(|n| {
            Some(
                Host::start(
                    config(&root.0, group, n, &members, true),
                    machines[n as usize - 1].clone(),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let current = leader(&hosts);
    for (index, slot) in hosts.iter_mut().enumerate() {
        if index != current {
            slot.take().unwrap().shutdown();
        }
    }
    let host = hosts[current].as_ref().unwrap();
    let term = host.status().term;
    let proposal = host.propose(term, b"possibly-submitted".to_vec()).unwrap();
    assert_eq!(
        proposal.wait(Duration::from_millis(200)),
        ProposalStatus::Unknown
    );
    assert!(host.status().committed.index < proposal.position.index);
    assert!(host.read_barrier(term, Duration::from_millis(100)).is_err());
    for (index, slot) in hosts.iter_mut().enumerate() {
        if index != current {
            *slot = Some(
                Host::start(
                    config(&root.0, group, index as u16 + 1, &members, false),
                    machines[index].clone(),
                )
                .unwrap(),
            );
        }
    }
    until(|| matches!(proposal.status(), ProposalStatus::Applied));
    until(|| machines.iter().all(|m| m.bytes() == b"possibly-submitted"));
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

/// Child entrypoint, invoked only by the recovery test below. It runs the same
/// host and durable application as a separate process so abort loses memory.
#[test]
#[ignore]
fn snapshot_process() {
    let Ok(root) = std::env::var("RAFT_HOST_TEST_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let members = std::env::var("RAFT_HOST_TEST_PEERS")
        .unwrap()
        .split(',')
        .enumerate()
        .map(|(i, address)| Peer {
            id: i as u16 + 1,
            address: address.to_owned(),
            endpoint: String::new(),
        })
        .collect::<Vec<_>>();
    let machine = Machine::open(root.join("app-3"));
    let host = Host::start(config(&root, 151, 3, &members, true), machine).unwrap();
    until(|| root.join("stop-child").exists());
    host.shutdown();
}

#[test]
fn interrupted_snapshot_stage_authority_and_generation_publication_recover() {
    for point in [
        "snapshot.staged",
        "snapshot.authority",
        "snapshot.published",
    ] {
        let root = Directory::new();
        let members = peers(3);
        let machines = (1..=2)
            .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
            .collect::<Vec<_>>();
        let hosts = (1..=2)
            .map(|n| {
                Some(
                    Host::start(
                        config(&root.0, 151, n, &members, true),
                        machines[n as usize - 1].clone(),
                    )
                    .unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let current = leader(&hosts);
        let host = hosts[current].as_ref().unwrap();
        let term = host.status().term;
        applied(
            &host.propose(term, b"survives-cutpoint".to_vec()).unwrap(),
            &hosts,
        );
        until(|| {
            machines
                .iter()
                .all(|machine| machine.bytes() == b"survives-cutpoint")
        });
        // Neither parent replica may retain an uncompacted alternative path.
        let cuts = hosts
            .iter()
            .flatten()
            .map(|host| host.checkpoint().unwrap())
            .collect::<Vec<_>>();
        let cut = *cuts.iter().max_by_key(|position| position.index).unwrap();
        let child_log = root.0.join("child-stderr");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "snapshot_process", "--nocapture"])
            .env("RAFT_HOST_TEST_ROOT", &root.0)
            .env(
                "RAFT_HOST_TEST_PEERS",
                members
                    .iter()
                    .map(|p| p.address.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .env("RAFT_HOST_CRASH_POINT", point)
            .env("RAFT_HOST_CRASH_GROUP", "151")
            .stderr(File::create(&child_log).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "snapshot cutpoint {point} not reached; child: {}; replicas: {:?}",
                    fs::read_to_string(&child_log).unwrap(),
                    hosts
                        .iter()
                        .map(|h| h.as_ref().map(Host::status))
                        .collect::<Vec<_>>()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            status.signal(),
            Some(6),
            "cutpoint must abort, not merely fail its test"
        );
        assert!(
            fs::read_to_string(&child_log)
                .unwrap()
                .contains(&format!("raft-host group 151 crash point {point}")),
            "child must reach the specifically requested durable boundary"
        );
        let machine = Machine::open(root.0.join("app-3"));
        let restarted =
            Host::start(config(&root.0, 151, 3, &members, false), machine.clone()).unwrap();
        until(|| {
            machine.bytes() == b"survives-cutpoint" && restarted.status().applied.index >= cut.index
        });
        assert!(restarted.status().applied.index >= cut.index);
        restarted.shutdown();
        for host in hosts.into_iter().flatten() {
            host.shutdown();
        }
    }
}

#[test]
fn first_add_expires_while_the_checkpoint_owns_the_disk() {
    use raft_host::{HandoffDeadline, HostError, LocalConfig, LocalHost};
    let root = Directory::new();
    let machine = Machine::open(root.0.join("rows"));
    let host = LocalHost::start(
        LocalConfig {
            initial_state: [0; 32],
            group: 72,
            directory: root.0.join("local"),
            create: true,
            sync_writes: true,
        },
        machine.clone(),
    )
    .unwrap();
    let before = host.status();
    assert_eq!(
        host.propose(before.term, b"before".to_vec())
            .unwrap()
            .status(),
        ProposalStatus::Applied
    );
    let (release, wait) = std::sync::mpsc::channel();
    *machine.pause_checkpoint.lock() = Some(wait);
    let peers = peers(2);
    std::thread::scope(|threads| {
        let checkpoint = threads.spawn(|| host.checkpoint().unwrap());
        until(|| machine.pause_checkpoint.lock().is_none());
        let address = mako_test_ports::address();
        let deadline = Instant::now() + Duration::from_millis(250);
        let result = host.transfer(
            before.term,
            before.membership.index,
            address,
            peers[0].endpoint.clone(),
            peers[1].clone(),
            Some(Arc::new(HandoffDeadline::new(deadline))),
        );
        let returned = Instant::now();
        release.send(()).unwrap();
        checkpoint.join().unwrap();
        assert!(
            matches!(result, Err(HostError::Timeout)),
            "{:?}",
            result.err()
        );
        assert!(returned >= deadline && returned < deadline + Duration::from_secs(2));
    });
    assert_eq!(host.status().membership, before.membership);
    assert_eq!(
        host.propose(before.term, b"after".to_vec())
            .unwrap()
            .status(),
        ProposalStatus::Applied
    );
    assert_eq!(machine.bytes(), b"beforeafter");
}

#[test]
fn a_lone_founder_moves_before_and_after_a_checkpoint_and_keeps_the_direct_writer() {
    use raft_host::{JournalPlacement, LocalHost};
    let root = Directory::new();
    let machine = Machine::open(root.0.join("rows"));
    // TEST-NET-1 is never a local address. The listener stays the caller's.
    let at = |port: u16| Peer { id: 1, address: format!("192.0.2.1:{port}"), endpoint: format!("192.0.2.1:{}", port + 1) };
    let open = |address: Option<Peer>, create| {
        let blank = Peer { id: 1, address: String::new(), endpoint: String::new() };
        let mut cfg = config(&root.0, 0, 1, &[address.unwrap_or(blank)], create);
        cfg.namespace = Some(5);
        cfg.listen = mako_test_ports::address();
        LocalHost::start_singleton(cfg, machine.clone(), &JournalPlacement::Local, None).unwrap()
    };
    let write = |host: &LocalHost, bytes: &[u8]| {
        assert!(host.raft().is_none(), "one server alone needs no Raft driver");
        let done = host.propose(host.status().term, bytes.to_vec()).unwrap();
        assert_eq!(done.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    };
    let host = open(Some(at(7000)), true);
    write(&host, b"a");
    host.checkpoint().unwrap();
    write(&host, b"b");
    let group = host.status().group;
    drop(host);
    let host = open(Some(at(7100)), false);
    let moved = host.status();
    assert_eq!((moved.group, &moved.membership.voters[..]), (group, &[at(7100)][..]));
    assert_eq!((moved.term, moved.membership.index), (2, moved.applied.index));
    write(&host, b"c");
    drop(host);
    let host = open(None, false);
    assert_eq!(host.status().membership, moved.membership);
    host.checkpoint().unwrap();
    write(&host, b"d");
    drop(host);
    let host = open(Some(at(7100)), false);
    assert_eq!(host.status().membership, moved.membership);
    assert_eq!(host.status().checkpoint.index, moved.applied.index + 1);
    // The first learner is told the saved pair, although the listener differs.
    let learner = Peer { id: 2, address: "192.0.2.2:7000".into(), endpoint: "192.0.2.2:7001".into() };
    let s = host.status();
    // This is still the first add, but index zero is stale after the move.
    let stale = host.add_first_learner(
        s.term,
        0,
        mako_test_ports::address(),
        at(7100).endpoint,
        learner.clone(),
    );
    assert!(matches!(stale, Err(raft_host::HostError::NotLeader)));
    let changed = host.add_first_learner(
        s.term,
        s.membership.index,
        mako_test_ports::address(),
        at(7000).endpoint,
        learner.clone(),
    );
    assert!(matches!(changed, Err(raft_host::HostError::Unavailable(_))));
    assert!(host.raft().is_none());
    assert_eq!(host.status().durable_sequence, s.durable_sequence);
    let raft = host.add_first_learner(s.term, s.membership.index, mako_test_ports::address(), at(7100).endpoint, learner.clone()).unwrap();
    assert_eq!(raft.status().membership.voters, [at(7100)]);
    drop(raft);
    drop(host);
    let host = open(Some(at(7100)), false);
    until(|| host.status().is_leader);
    assert_eq!(host.status().membership.learners, [learner]);
    assert_eq!(machine.bytes(), b"abcd");
}

#[test]
fn missing_parent_during_log_creation_is_retryable_but_missing_format_is_damage() {
    use raft_host::{HostError, LocalConfig, LocalHost};
    let root = Directory::new();
    let mut config = LocalConfig {
        initial_state: [0; 32],
        group: 71,
        directory: root.0.join("log"),
        create: true,
        sync_writes: true,
    };
    let machine = Machine::open(root.0.join("rows"));
    let lease = root.0.join(".log.lock");
    std::os::unix::fs::symlink("unavailable/lock", &lease).unwrap();
    let open = |config| LocalHost::start(config, machine.clone());
    assert!(matches!(open(config.clone()), Err(HostError::Storage(_))));
    assert!(!config.directory.exists());
    fs::remove_file(lease).unwrap();
    drop(open(config.clone()).unwrap());
    config.create = false;
    fs::remove_file(config.directory.join("FORMAT")).unwrap();
    assert!(matches!(open(config), Err(HostError::Corruption(_))));
}

#[test]
fn local_log_rejects_a_different_initial_application_state() {
    use raft_host::{LocalConfig, LocalHost};
    let root = Directory::new();
    let mut config = LocalConfig {
        initial_state: [7; 32], group: 71,
        directory: root.0.join("log"), create: true, sync_writes: true,
    };
    let machine = Machine::open(root.0.join("rows"));
    drop(LocalHost::start(config.clone(), machine.clone()).unwrap());
    config.create = false;
    drop(LocalHost::start(config.clone(), machine.clone()).unwrap());
    for wrong in [[8; 32], [0; 32]] {
        config.initial_state = wrong;
        assert!(LocalHost::start(config.clone(), machine.clone()).is_err());
    }
}

#[test]
fn local_log_replays_a_saved_decision_after_application_failure() {
    use raft_host::{LocalConfig, LocalHost};
    let root = Directory::new();
    let config = LocalConfig {
        initial_state: [0; 32],
        group: 71,
        directory: root.0.join("log"),
        create: true,
        sync_writes: true,
    };
    let machine = Machine::open(root.0.join("rows"));
    let log = LocalHost::start(config.clone(), machine.clone()).unwrap();
    machine.fail.store(true, Ordering::SeqCst);
    let proposal = log.propose(1, b"saved decision".to_vec()).unwrap();
    assert!(proposal.is_committed());
    assert!(matches!(
        proposal.status(),
        ProposalStatus::StorageFailed(_)
    ));
    assert!(machine.bytes().is_empty());
    assert!(log.propose(1, b"must not append".to_vec()).is_err());
    drop(log);
    drop(machine);
    let machine = Machine::open(root.0.join("rows"));
    let config = LocalConfig {
        create: false,
        ..config
    };
    let log = LocalHost::start(config.clone(), machine.clone()).unwrap();
    assert_eq!(machine.bytes(), b"saved decision");
    assert_eq!(log.status().applied, Position { index: 2, term: 1 });
    drop(log);
    let log = LocalHost::start(config, machine.clone()).unwrap();
    assert_eq!(machine.bytes(), b"saved decision");
    assert_eq!(
        log.propose(1, b" next".to_vec())
            .unwrap()
            .wait(Duration::from_secs(1)),
        ProposalStatus::Applied
    );
    assert_eq!(machine.bytes(), b"saved decision next");
    drop(log);
    machine
        .apply(
            Position { index: 4, term: 1 },
            Some(b"unexpected applied state"),
        )
        .unwrap();
    assert!(LocalHost::start(
        LocalConfig {
            initial_state: [0; 32],
            group: 71,
            directory: root.0.join("log"),
            create: false,
            sync_writes: true
        },
        machine
    )
    .is_err());
}

#[test]
fn local_and_raft_drivers_write_the_same_rocksdb_entry_format() {
    use raft_host::{LocalConfig, LocalHost};
    use raft_store::{
        base::{entry_key, Base},
        rocks::RocksBase,
    };
    let root = Directory::new();
    let payload = b"\0prepare\xffimmutable-intent";
    let local_path = root.0.join("local");
    let local = LocalHost::start(
        LocalConfig {
            initial_state: [0; 32],
            group: 72,
            directory: local_path.clone(),
            create: true,
            sync_writes: true,
        },
        Machine::open(root.0.join("local-rows")),
    )
    .unwrap();
    let local_proposal = local.propose(1, payload.to_vec()).unwrap();
    assert_eq!(local_proposal.status(), ProposalStatus::Applied);
    drop(local);
    let cfg = config(&root.0, 72, 1, &peers(1), true);
    let raft_path = cfg.directory.clone();
    let raft = Host::start(cfg, Machine::open(root.0.join("raft-rows"))).unwrap();
    until(|| raft.status().is_leader && raft.status().applied.index > 0);
    let raft_proposal = raft.propose(raft.status().term, payload.to_vec()).unwrap();
    assert_eq!(
        raft_proposal.wait(Duration::from_secs(10)),
        ProposalStatus::Applied
    );
    raft.shutdown();
    drop(raft);
    let local = RocksBase::open_journal(&local_path.join("base"), false, true).unwrap();
    let raft = RocksBase::open_journal(&raft_path.join("base"), false, true).unwrap();
    let a = local
        .get(&entry_key(local_proposal.position.index))
        .unwrap()
        .unwrap();
    let b = raft
        .get(&entry_key(raft_proposal.position.index))
        .unwrap()
        .unwrap();
    assert_eq!(&a[8..], &b[8..]);
    assert_eq!(&a[8..], raft_store::journal::encode_command(Some(payload)));
    assert_eq!(
        local.get(raft_store::journal::KEY_FORMAT).unwrap(),
        raft.get(raft_store::journal::KEY_FORMAT).unwrap()
    );
    assert_ne!(
        local.get(raft_store::journal::KEY_AUTHORITY).unwrap(),
        raft.get(raft_store::journal::KEY_AUTHORITY).unwrap()
    );
}

#[test]
fn local_checkpoint_failure_keeps_log_and_retry_uses_another_generation() {
    use raft_host::{LocalConfig, LocalHost};
    struct InterruptedCheckpoint {
        machine: Arc<Machine>,
        fail: AtomicBool,
    }
    impl StateMachine for InterruptedCheckpoint {
        fn applied_position(&self) -> Result<Position, String> {
            self.machine.applied_position()
        }
        fn apply(&self, p: Position, bytes: Option<&[u8]>) -> Result<(), String> {
            self.machine.apply(p, bytes)
        }
        fn create_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            self.machine.create_checkpoint(path, p)?;
            if self.fail.swap(false, Ordering::SeqCst) {
                Err("injected checkpoint interruption before publication".into())
            } else {
                Ok(())
            }
        }
        fn validate_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            self.machine.validate_checkpoint(path, p)
        }
        fn publish_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            self.machine.publish_checkpoint(path, p)
        }
    }
    let root = Directory::new();
    let config = LocalConfig {
        initial_state: [0; 32],
        group: 72,
        directory: root.0.join("log"),
        create: true,
        sync_writes: true,
    };
    let data = root.0.join("application");
    let machine = Arc::new(InterruptedCheckpoint {
        machine: Machine::open(data.clone()),
        fail: AtomicBool::new(true),
    });
    let log = LocalHost::start(config.clone(), machine).unwrap();
    assert_eq!(
        log.propose(1, b"committed".to_vec()).unwrap().status(),
        ProposalStatus::Applied
    );
    assert!(log.checkpoint().is_err());
    drop(log);
    // Simulate loss of the entire volatile application. No checkpoint reference
    // was committed; recovery must still find the full authoritative log.
    fs::remove_dir_all(&data).unwrap();
    let config = LocalConfig {
        create: false,
        ..config
    };
    let machine = Machine::open(data.clone());
    let log = LocalHost::start(config.clone(), machine.clone()).unwrap();
    assert_eq!(machine.bytes(), b"committed");
    assert_eq!(
        fs::read_dir(config.directory.join("checkpoints"))
            .unwrap()
            .count(),
        0,
        "unpublished attempt reclaimed only after recovery"
    );
    assert_eq!(log.status().applied_bytes_since_checkpoint, 9);
    let cut = log.checkpoint().unwrap();
    assert_eq!(cut.index, 2);
    assert_eq!(log.status().checkpoint, cut);
    assert_eq!(log.status().applied_bytes_since_checkpoint, 0);
    let old: Vec<_> = fs::read_dir(config.directory.join("checkpoints"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(old.len(), 1);
    fs::create_dir(config.directory.join("checkpoints/999-1-abc")).unwrap();
    fs::write(
        config.directory.join("images/999-1.img.tmp"),
        b"unpublished",
    )
    .unwrap();
    assert_eq!(
        log.propose(1, b" retained".to_vec()).unwrap().status(),
        ProposalStatus::Applied
    );
    assert_eq!(log.checkpoint().unwrap().index, 3);
    assert!(
        !old[0].exists(),
        "old generation retired after new durable reference"
    );
    assert_eq!(
        fs::read_dir(config.directory.join("checkpoints"))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(
        fs::read_dir(config.directory.join("images"))
            .unwrap()
            .count(),
        1
    );
    drop(log);
    drop(machine);
    fs::remove_dir_all(&data).unwrap();
    let machine = Machine::open(data);
    let log = LocalHost::start(config, machine.clone()).unwrap();
    assert_eq!(machine.bytes(), b"committed retained");
    assert_eq!(log.status().checkpoint, Position { index: 3, term: 1 });
    assert_eq!(log.status().applied_bytes_since_checkpoint, 0);
    assert_eq!(
        log.propose(1, b" suffix".to_vec()).unwrap().status(),
        ProposalStatus::Applied
    );
    assert_eq!(machine.bytes(), b"committed retained suffix");
    assert_eq!(log.status().applied_bytes_since_checkpoint, 7);
}

#[test]
fn a_shared_wire_version_still_requires_matching_durability() {
    let root = Directory::new();
    let members = peers(2);
    let hosts = [1, 2].map(|id| {
        let mut cfg = config(&root.0, 881, id, &members, true);
        cfg.sync_writes = id == 1;
        let machine = Machine::open(root.0.join(format!("machine-{id}")));
        Host::start(cfg, machine).unwrap()
    });
    let mismatch = "wrong Raft version or durability policy";
    // Incompatible voters never establish contact. After three election
    // timeouts the public status prefixes the rejection with the contact diagnostic.
    let expired = format!(
        "no contact with a leader for three election timeouts (none since startup). {mismatch}"
    );
    until(|| {
        let mut both_rejected = true;
        for host in &hosts {
            let status = host.status();
            assert!(
                !status.is_leader && status.committed.index == 0 && status.applied.index == 0,
                "{status:?}"
            );
            let expected = if status.contact_expired {
                expired.as_str()
            } else {
                mismatch
            };
            both_rejected &= status.stalled.as_deref() == Some(expected);
        }
        both_rejected
    });
    for host in hosts {
        host.shutdown();
    }
}

#[test]
fn different_initial_application_states_cannot_form_a_quorum() {
    let root = Directory::new();
    let members = peers(2);
    let mut hosts = Vec::new();
    for id in 1..=2 {
        let mut cfg = config(&root.0, 880, id, &members, true);
        cfg.initial_state = [id as u8;32];
        let machine = Machine::open(root.0.join(format!("machine-{id}")));
        hosts.push(Host::start(cfg, machine).unwrap());
    }
    let end = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < end {
        assert!(hosts.iter().all(|h| !h.status().is_leader && h.status().committed.index == 0));
        std::thread::sleep(Duration::from_millis(20));
    }
    for host in hosts { host.shutdown(); }
}

#[test]
fn offline_conversion_keeps_membership_and_configuration_cas_rejects_stale_index() {
    let root = Directory::new();
    let all = peers(2);
    let cfg = config(&root.0, 411, 1, &all[..1], true);
    let machine = Machine::open(root.0.join("app"));
    let host = Host::start(cfg.clone(), machine.clone()).unwrap();
    until(||host.status().is_leader);
    host.read_barrier(host.status().term,Duration::from_secs(5)).unwrap();
    let addition = change(&host,MembershipChange::AddLearner(all[1].clone()));
    assert_eq!(addition.wait(Duration::from_secs(5)),ProposalStatus::Applied);
    assert!(matches!(host.change_membership_at(host.status().term,0,MembershipChange::Remove(2)),Err(AdmissionError::InvalidMembership(_))));
    let group = host.status().group;
    let expected = host.status().membership;
    host.shutdown(); drop(host);
    let source=raft_host::offline::Log::open(raft_host::offline::Mode::Replicated(cfg.clone())).unwrap();
    source.recover(&*machine).unwrap();
    let destination=root.0.join("converted-log");
    source.copy_checkpoint(&destination,&*machine).unwrap();
    drop(source);
    let mut cfg=cfg; cfg.create=false; cfg.directory=destination;
    let host=Host::start(cfg,machine).unwrap();
    assert_eq!(host.status().group,group);
    assert_eq!(host.status().membership,expected);
    until(||host.status().is_leader);
    host.read_barrier(host.status().term,Duration::from_secs(5)).unwrap();
    host.shutdown();
}

#[test]
fn late_learner_after_original_voters_leave_replays_configuration_history() {
    late_learner(false);
}
#[test]
fn late_learner_after_original_voters_leave_installs_snapshot_membership() {
    late_learner(true);
}
fn late_learner(compact: bool) {
    let root = Directory::new();
    let all = peers(4);
    let seeds = all[..1].to_vec();
    let start = |id: u16, group, create| {
        let mut cfg = config(&root.0, group, id, &all, create);
        cfg.peers = seeds.clone();
        Host::start(cfg, Machine::open(root.0.join(format!("app-{id}")))).unwrap()
    };
    let first = start(1, 412, true);
    let group = first.status().group;
    let second = start(2, group, true);
    until(|| first.status().is_leader);
    first
        .read_barrier(first.status().term, Duration::from_secs(5))
        .unwrap();
    for request in [
        MembershipChange::AddLearner(all[1].clone()),
        MembershipChange::Promote(2),
    ] {
        assert_eq!(
            change(&first, request).wait(Duration::from_secs(5)),
            ProposalStatus::Applied
        );
    }
    until(|| second.status().membership.is_voter(2));
    let removal = change(&first, MembershipChange::Remove(1));
    assert!(matches!(
        removal.wait(Duration::from_secs(5)),
        ProposalStatus::Applied | ProposalStatus::Committed | ProposalStatus::Unknown
    ));
    until(|| second.status().is_leader);
    first.shutdown();
    second
        .read_barrier(second.status().term, Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        change(&second, MembershipChange::AddLearner(all[2].clone())).wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    // A blank learner always needs an image that authorizes its own add,
    // even if the leader already has an image from the original voter.
    let joined_at = second.status().membership.index;
    if compact {
        second.checkpoint().unwrap();
    }
    let third = start(3, group, true);
    until(|| third.status().applied.index >= joined_at);
    assert_eq!(third.status().checkpoint.index, joined_at);
    assert_eq!(third.status().membership, second.status().membership);
    third.shutdown();
    drop(third);

    // An established learner can replay a later configuration from the
    // retained log, or install a newer image if the leader compacted it.
    let add = change(&second, MembershipChange::AddLearner(all[3].clone()));
    assert_eq!(add.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    let added_at = add.position.index;
    if compact {
        assert_eq!(second.checkpoint().unwrap(), add.position);
    }
    let third = start(3, group, false);
    until(|| third.status().membership.index == added_at);
    assert_eq!(third.status().membership, second.status().membership);
    assert_eq!(
        change(&second, MembershipChange::Promote(3)).wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| third.status().membership.is_voter(3));
    assert_eq!(third.status().membership.removed, vec![1]);
    let installed = third.status().checkpoint.index;
    assert!(installed > 0);
    assert_eq!(installed >= added_at, compact);
    assert_eq!(installed, if compact { added_at } else { joined_at });
    second.shutdown();
    third.shutdown();
}
