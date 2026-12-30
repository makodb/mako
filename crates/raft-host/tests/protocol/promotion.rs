use super::*;
use raft_host::{LearnerStatus, PromotionLimits};

fn pair(root: &Path, group: u64, timeout: Duration) -> (Host, Host, Arc<Machine>) {
    let (first, second, [_, learner]) = pair_with_machines(root, group, timeout);
    (first, second, learner)
}

fn pair_with_machines(
    root: &Path,
    group: u64,
    timeout: Duration,
) -> (Host, Host, [Arc<Machine>; 2]) {
    let all = peers(2);
    let start = |group, node, machine| {
        let mut cfg = config(root, group, node, &all, true);
        cfg.peers = all[..1].to_vec();
        cfg.election_timeout = timeout;
        Host::start(cfg, machine).unwrap()
    };
    let machines = [1, 2].map(|n| Machine::open(root.join(format!("app-{n}"))));
    let first = start(group, 1, machines[0].clone());
    let second = start(first.status().group, 2, machines[1].clone());
    until(|| first.status().is_leader);
    let addition = change(&first, MembershipChange::AddLearner(all[1].clone()));
    assert_eq!(
        addition.wait(Duration::from_secs(10)),
        ProposalStatus::Applied
    );
    until(|| first.status().learners.first().is_some_and(|p| p.ready));
    assert!(second.status().checkpoint.index >= addition.position.index);
    (first, second, machines)
}

fn learner(host: &Host) -> LearnerStatus {
    let status = host.status();
    assert!(status.is_leader, "{status:?}");
    assert_eq!(status.learners.len(), 1);
    status.learners[0]
}

// Populate the gap before starting the learner's freshness interval. Let
// one empty user write through after setup, even if persisting the gap took
// several election intervals. Real batch backoff splits the marker from the
// withheld suffix. The leader must receive an actual current-term reply.
fn stage_gap<T>(leader: &Host, joining: &Host, append: impl FnOnce() -> T) -> T {
    let id = joining.status().node;
    joining.set_isolated(true);
    let marker = leader.propose(leader.status().term, Vec::new()).unwrap();
    assert_eq!(marker.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    let through = marker.position.index;
    leader.set_replication_hook(move |peer, _, rpc, _| {
        peer != id
            || matches!(rpc, raft_host::ReplicationRpc::Append { previous, entries, .. }
            if previous.index + entries as u64 <= through)
    });
    let result = append();
    joining.set_isolated(false);
    until(|| {
        leader
            .status()
            .learners
            .iter()
            .any(|p| p.id == id && p.matched == through && !p.offline && p.entries_behind > 0)
    });
    joining.set_isolated(true);
    leader.set_replication_hook(|_, _, _, _| true);
    result
}

#[test]
fn silent_learner_expires_even_at_the_tip_and_deadline_does_not_enqueue_a_promotion() {
    let root = Directory::new();
    let (first, second, _) = pair(&root.0, 421, Duration::from_millis(300));
    second.set_isolated(true);
    until(|| learner(&first).offline);
    let gap = learner(&first);
    assert_eq!((gap.entries_behind, gap.bytes_behind), (0, 0));
    assert!(!gap.ready);
    let status = first.status();
    let start = Instant::now();
    let deadline = start + Duration::from_millis(120);
    assert!(matches!(
        first.change_membership_at_until(
            status.term, status.membership.index, MembershipChange::Promote(2), deadline,
        ),
        Err(AdmissionError::LearnerNotCaughtUp(s)) if s == gap
    ));
    assert!(Instant::now() >= deadline);
    assert_eq!(first.status().membership, status.membership);
    let write = first
        .propose(status.term, b"still one voter".to_vec())
        .unwrap();
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    second.set_isolated(false);
    until(|| learner(&first).ready && learner(&first).entries_behind == 0);
    assert_eq!(first.status().membership, status.membership);
    first.shutdown();
    second.shutdown();
}

#[test]
fn entry_and_byte_limits_apply_live_to_the_same_confirmed_prefix() {
    let root = Directory::new();
    let (first, second, _) = pair(&root.0, 422, Duration::from_secs(3));
    let status = first.status();
    stage_gap(&first, &second, || {
        for n in [1, 7, 13] {
            assert_eq!(
                first
                    .propose(status.term, vec![42; n])
                    .unwrap()
                    .wait(Duration::from_secs(5)),
                ProposalStatus::Applied
            );
        }
    });
    let gap = learner(&first);
    assert!(!gap.offline);
    assert_eq!((gap.entries_behind, gap.bytes_behind), (3, 21));
    assert_eq!(gap.last - gap.matched, 3);
    for (max_entries, max_bytes, ready) in [
        (2, 21, false),
        (3, 21, true),
        (4, 21, true),
        (3, 20, false),
        (3, 22, true),
        (3, 0, false),
        (0, 21, false),
    ] {
        let limits = PromotionLimits {
            max_entries,
            max_bytes,
        };
        first.set_promotion_limits(limits).unwrap();
        assert_eq!(first.status().promotion, limits);
        let observed = learner(&first);
        assert_eq!(observed, LearnerStatus { ready, ..gap });
        if !ready {
            assert!(matches!(
                first.change_membership(status.term, MembershipChange::Promote(2)),
                Err(AdmissionError::LearnerNotCaughtUp(s)) if s == observed
            ));
        }
    }
    let proposal = std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            first.change_membership_at_until(
                status.term,
                status.membership.index,
                MembershipChange::Promote(2),
                Instant::now() + Duration::from_secs(5),
            )
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(!waiter.is_finished());
        first
            .set_promotion_limits(PromotionLimits {
                max_entries: 3,
                max_bytes: 21,
            })
            .unwrap();
        waiter.join().unwrap().unwrap()
    });
    assert_eq!(proposal.position.index, gap.last + 1);
    assert_eq!(
        proposal.wait(Duration::from_secs(5)),
        ProposalStatus::Committed
    );
    assert!(proposal.is_committed());
    assert_eq!(first.status().applied, proposal.position);
    assert_eq!(first.status().membership_confirmed, 1);
    assert!(first.status().learners.is_empty());
    // The new voter is behind. No proposal may commit on the old quorum.
    let write = first.propose(status.term, vec![43]).unwrap();
    assert!(!write.is_committed());
    second.set_isolated(false);
    assert_eq!(
        proposal.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    assert_eq!(first.status().membership_confirmed, 2);
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| second.status().applied.index >= write.position.index);
    first.shutdown();
    second.shutdown();
}

#[test]
fn compacted_gap_needs_another_snapshot_and_chunks_are_not_acknowledgements() {
    let root = Directory::new();
    let (first, second, machine) = pair(&root.0, 423, Duration::from_millis(300));
    second.set_isolated(true);
    let term = first.status().term;
    let write = first.propose(term, b"covered".to_vec()).unwrap();
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    let cut = first.checkpoint().unwrap();
    assert_eq!(cut, write.position);
    let tail = first.propose(term, b"-tail".to_vec()).unwrap();
    assert_eq!(tail.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| learner(&first).offline);
    let gap = learner(&first);
    assert!(gap.snapshot_required && !gap.ready);
    assert_eq!(gap.entries_behind, 2);
    // The byte gap includes the compacted command.
    assert_eq!(gap.bytes_behind, 12);
    // Hold the application's publication lock. The leader must wait for
    // the completed install even after the entire file has arrived.
    let guard = machine.state.lock();
    second.set_isolated(false);
    until(|| learner(&first).installing_snapshot);
    assert!(matches!(
        first.change_membership(term, MembershipChange::Promote(2)),
        Err(AdmissionError::LearnerNotCaughtUp(s)) if s.snapshot_required && !s.ready
    ));
    drop(guard);
    let proposal = change(&first, MembershipChange::Promote(2));
    assert_eq!(
        proposal.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| second.status().membership.is_voter(2));
    assert_eq!(second.status().checkpoint, cut);
    until(|| machine.bytes() == b"covered-tail");
    first.shutdown();
    second.shutdown();
}

/// The leader compacts to a cut that it fixed before the promotion request.
/// The learner still lacks an entry below that cut, so it is about to need a
/// snapshot although its gap is one entry and it answered a moment ago.
#[test]
fn a_checkpoint_in_progress_blocks_a_learner_that_lacks_entries_below_its_cut() {
    let root = Directory::new();
    let (first, second, machines) = pair_with_machines(&root.0, 428, Duration::from_secs(3));
    let term = first.status().term;
    let (release, paused) = std::sync::mpsc::channel();
    *machines[0].pause_checkpoint.lock() = Some(paused);
    second.set_isolated(true);
    let write = first.propose(term, b"covered".to_vec()).unwrap();
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    std::thread::scope(|scope| {
        let checkpoint = scope.spawn(|| first.checkpoint().unwrap());
        until(|| machines[0].pause_checkpoint.lock().is_none());
        let refusal = first
            .change_membership(term, MembershipChange::Promote(2))
            .err();
        release.send(()).unwrap();
        assert!(
            matches!(refusal, Some(AdmissionError::LearnerNotCaughtUp(s))
                if !s.offline && s.entries_behind == 1 && s.snapshot_required && !s.ready),
            "{refusal:?}"
        );
        assert_eq!(checkpoint.join().unwrap(), write.position);
    });
    second.set_isolated(false);
    let promotion = change(&first, MembershipChange::Promote(2));
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| machines[1].bytes() == b"covered");
    assert_eq!(second.status().checkpoint, write.position);
    first.shutdown();
    second.shutdown();
}

/// A pending promotion protects the entries the learner actually lacks.
#[test]
fn no_checkpoint_discards_entries_needed_by_an_uncommitted_promotion() {
    let root = Directory::new();
    let all = peers(3);
    let hosts = [1, 2, 3].map(|node| {
        let mut cfg = config(&root.0, 430, node, &all, true);
        cfg.peers = all[..2].to_vec();
        cfg.election_timeout = Duration::from_secs(3);
        Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap()
    });
    until(|| hosts[..2].iter().any(|h| h.status().is_leader));
    let old = usize::from(!hosts[0].status().is_leader);
    let (leader, voter) = (&hosts[old], &hosts[1 - old]);
    let addition = change(leader, MembershipChange::AddLearner(all[2].clone()));
    assert_eq!(
        addition.wait(Duration::from_secs(10)),
        ProposalStatus::Applied
    );
    until(|| learner(leader).ready);
    let term = leader.status().term;
    hosts[2].set_isolated(true);
    let write = leader.propose(term, b"row".to_vec()).unwrap();
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    assert_eq!(learner(leader).entries_behind, 1);
    voter.set_isolated(true);
    let promotion = leader
        .change_membership(term, MembershipChange::Promote(3))
        .unwrap();
    let refusal = leader.checkpoint().err();
    let committed = promotion.is_committed();
    assert!(!committed);
    assert!(
        matches!(&refusal, Some(raft_host::HostError::Busy(why)) if why.contains("pending")),
        "{refusal:?}"
    );
    hosts[2].set_isolated(false);
    until(|| learner(leader).matched >= write.position.index);
    assert!(!promotion.is_committed());
    assert_eq!(leader.checkpoint().unwrap(), write.position);
    voter.set_isolated(false);
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    assert_eq!(leader.checkpoint().unwrap(), promotion.position);
    for host in &hosts {
        host.shutdown();
    }
}

/// A new leader knows nothing of the installation its predecessor started. The
/// learner's log may already reach the tip while its application does not.
#[test]
fn a_learner_installing_a_snapshot_is_not_ready_for_a_new_leader() {
    let root = Directory::new();
    let all = peers(4);
    let machine = Machine::open(root.0.join("app-4"));
    let start = |node, machine| {
        let mut cfg = config(&root.0, 429, node, &all, true);
        cfg.peers = all[..3].to_vec();
        cfg.election_timeout = Duration::from_secs(2);
        Host::start(cfg, machine).unwrap()
    };
    let hosts = (1..=3)
        .map(|n| Some(start(n, Machine::open(root.0.join(format!("app-{n}"))))))
        .collect::<Vec<_>>();
    let fourth = start(4, machine.clone());
    let original = retention::defer_other_voter(&hosts);
    let old = hosts[original].as_ref().unwrap();
    let addition = change(old, MembershipChange::AddLearner(all[3].clone()));
    applied(&addition, &hosts);
    until(|| learner(old).ready);
    fourth.set_isolated(true);
    let term = old.status().term;
    let write = old.propose(term, b"covered".to_vec()).unwrap();
    applied(&write, &hosts);
    // Only this leader compacts. Its successor could serve the whole log.
    assert_eq!(old.checkpoint().unwrap(), write.position);
    let guard = machine.state.lock();
    fourth.set_isolated(false);
    // The snapshot is in the learner's log, but not in its application.
    until(|| fourth.status().committed.index >= write.position.index);
    assert!(fourth.status().applied.index < write.position.index);
    old.step_down(term, Instant::now() + Duration::from_secs(30))
        .unwrap();
    resume_followers(&hosts, original);
    let elected = leader(&hosts);
    assert_ne!(elected, original);
    let current = hosts[elected].as_ref().unwrap();
    until(|| {
        let s = current.status();
        s.is_leader && s.term > term && s.committed.term == s.term
    });
    let term = current.status().term;
    let watch = Instant::now();
    while watch.elapsed() < Duration::from_secs(1) {
        let refusal = current
            .change_membership(term, MembershipChange::Promote(4))
            .err();
        assert!(
            matches!(refusal, Some(AdmissionError::LearnerNotCaughtUp(s)) if !s.ready),
            "{refusal:?} {:?}",
            fourth.status()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(fourth.status().applied.index < write.position.index);
    drop(guard);
    until(|| learner(current).ready);
    let promotion = change(current, MembershipChange::Promote(4));
    applied(&promotion, &hosts);
    until(|| fourth.status().membership.is_voter(4) && machine.bytes() == b"covered");
    fourth.shutdown();
    for host in hosts.iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn waiting_for_a_learner_is_fenced_by_the_leader_term_and_membership_index() {
    let root = Directory::new();
    let all = peers(4);
    let start = |node| {
        let mut cfg = config(&root.0, 424, node, &all, true);
        cfg.peers = all[..3].to_vec();
        Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap()
    };
    let hosts = (1..=3).map(|n| Some(start(n))).collect::<Vec<_>>();
    let fourth = start(4);
    fourth.set_isolated(true);
    let original = retention::defer_other_voter(&hosts);
    let old = hosts[original].as_ref().unwrap();
    let addition = change(old, MembershipChange::AddLearner(all[3].clone()));
    applied(&addition, &hosts);
    let status = old.status();
    let index = status.membership.index;
    until(|| {
        hosts
            .iter()
            .flatten()
            .all(|h| h.status().membership.index == index)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            old.change_membership_at_until(
                status.term,
                index,
                MembershipChange::Promote(4),
                deadline,
            )
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(!waiting.is_finished());
        old.step_down(status.term, deadline).unwrap();
        assert!(matches!(
            waiting.join().unwrap(),
            Err(AdmissionError::NotLeader { .. })
        ));
    });
    resume_followers(&hosts, original);
    let elected = leader(&hosts);
    assert_ne!(elected, original);
    let current = hosts[elected].as_ref().unwrap();
    let term = current.status().term;
    assert!(term > status.term);
    assert!(learner(current).offline);
    assert!(matches!(
        current.change_membership_at_until(term, index - 1, MembershipChange::Promote(4), deadline),
        Err(AdmissionError::InvalidMembership(_))
    ));
    fourth.set_isolated(false);
    let promotion = current
        .change_membership_at_until(term, index, MembershipChange::Promote(4), deadline)
        .unwrap();
    applied(&promotion, &hosts);
    until(|| fourth.status().membership.is_voter(4));
    assert!(current.status().learners.is_empty());
    fourth.shutdown();
    for host in hosts.iter().flatten() {
        host.shutdown();
    }
}

#[test]
fn reelected_leader_must_earn_new_learner_credit() {
    let root = Directory::new();
    let timeout = Duration::from_secs(3);
    let (first, second, _) = pair(&root.0, 426, timeout);
    let row = first
        .propose(first.status().term, b"later cut".to_vec())
        .unwrap();
    until(|| second.status().applied == row.position && learner(&first).entries_behind == 0);
    assert_eq!(second.checkpoint().unwrap(), row.position);
    until(|| learner(&first).ready && learner(&first).matched == row.position.index);
    let old = first.status();
    assert!(old.checkpoint.index < row.position.index);
    let start = Instant::now();
    second.set_isolated(true);
    first.step_down(old.term, start + timeout).unwrap();
    first.defer_election(Instant::now(), false).unwrap();
    first.campaign().unwrap();
    // Until the new term's no-op commits, all membership changes are
    // refused as pending, before the learner's readiness is considered.
    until(|| {
        let elected = first.status();
        elected.is_leader && elected.term > old.term && elected.committed.term == elected.term
    });
    assert!(start.elapsed() < timeout);
    let status = first.status();
    let refusal = first
        .change_membership(status.term, MembershipChange::Promote(2))
        .err();
    assert!(
        matches!(refusal, Some(AdmissionError::LearnerNotCaughtUp(s))
            if s.offline && !s.ready && s.matched == 0),
        "{refusal:?} {status:?}"
    );
    // The learner already compacted beyond the leader's older image. Probe
    // the retained suffix in this term rather than replaying that cut forever.
    first
        .set_promotion_limits(PromotionLimits {
            max_entries: 0,
            ..Default::default()
        })
        .unwrap();
    second.set_isolated(false);
    until(|| learner(&first).ready);
    assert_eq!(learner(&first).entries_behind, 0);
    let promotion = change(&first, MembershipChange::Promote(2));
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| second.status().membership.is_voter(2));
    first.shutdown();
    second.shutdown();
}

#[test]
fn uncommitted_entries_count_against_both_limits() {
    let root = Directory::new();
    let all = peers(4);
    let hosts = (1..=4)
        .map(|node| {
            let mut cfg = config(&root.0, 425, node, &all, true);
            cfg.peers = all[..3].to_vec();
            cfg.election_timeout = Duration::from_secs(3);
            Some(Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap())
        })
        .collect::<Vec<_>>();
    let elected = leader(&hosts[..3]);
    let current = hosts[elected].as_ref().unwrap();
    let addition = change(current, MembershipChange::AddLearner(all[3].clone()));
    applied(&addition, &hosts);
    until(|| learner(current).ready && learner(current).entries_behind == 0);
    current.set_isolated(true);
    let term = current.status().term;
    let pending = current.propose(term, vec![1; 511]).unwrap();
    assert!(!pending.is_committed());
    for (max_entries, max_bytes) in [(0, 511), (1, 510)] {
        current
            .set_promotion_limits(PromotionLimits {
                max_entries,
                max_bytes,
            })
            .unwrap();
        let gap = learner(current);
        assert_eq!(gap.last, pending.position.index);
        assert_eq!((gap.entries_behind, gap.bytes_behind), (1, 511));
        assert!(!gap.ready && !gap.offline);
        assert!(matches!(
            current.change_membership(term, MembershipChange::Promote(4)),
            Err(AdmissionError::LearnerNotCaughtUp(s)) if s == gap
        ));
    }
    current.set_isolated(false);
    applied(&pending, &hosts);
    until(|| learner(current).ready);
    for host in hosts.iter().flatten() {
        host.shutdown();
    }
}

#[path = "transfers.rs"]
mod transfers;
