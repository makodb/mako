use super::*;
use raft_host::ReplicationRpc;
use std::sync::mpsc;

// One-shot rendezvous. A panic in the driver must still release the worker.
fn pause() -> (
    impl Fn() + Sync + Send,
    mpsc::Receiver<()>,
    mpsc::Sender<()>,
) {
    let (ready, waiting) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    let once = AtomicBool::new(false);
    let pause = move || {
        if !once.swap(true, Ordering::SeqCst) {
            let _ = ready.send(());
            let _ = held.lock().recv_timeout(Duration::from_secs(15));
        }
    };
    (pause, waiting, release)
}

#[track_caller]
fn wait_for_worker(waiting: &mpsc::Receiver<()>) {
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn retiring_the_first_learner_image_does_not_interrupt_leader_contact() {
    let root = Directory::new();
    let election = Duration::from_millis(300);
    let (first, second, [machine, _]) = pair_with_machines(&root.0, 445, election);
    let old = first.status().checkpoint;
    let image = |p: Position| {
        root.0
            .join("raft-1/images")
            .join(raft_store::images::name(p.index, p.term))
    };
    let promotion = change(&first, MembershipChange::Promote(2));
    assert_eq!(
        promotion.wait(Duration::from_secs(10)),
        ProposalStatus::Applied
    );
    let term = promotion.position.term;
    let (hold, held, release) = pause();
    *machine.pause_retirement.lock() = Some(Box::new(move |cut| {
        assert_eq!(cut, old);
        hold();
    }));
    let current = first.checkpoint().unwrap();
    assert_eq!(current, promotion.position);
    wait_for_worker(&held);
    assert!(image(old).is_file() && image(current).is_file());
    // Hold removal across a full randomized election interval. A read
    // needs freshly acknowledged heartbeats in the two-voter configuration.
    std::thread::sleep(election * 2);
    assert_eq!(
        first.read_barrier(term, Duration::from_secs(2)).unwrap(),
        current
    );
    assert_eq!(second.status().term, term);
    release.send(()).unwrap();
    let write = first.propose(term, b"after retirement".to_vec()).unwrap();
    // The contact check above must hold in the promotion term. A slow
    // journal write after release can outlast that term. Follow the same
    // proposal, then observe unlink on its independent retirement worker.
    retention::wait_applied(&write, Instant::now() + Duration::from_secs(5));
    until(|| !image(old).exists());
    assert!(!image(old).exists() && image(current).is_file());
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_retirement_error_still_fences_the_host() {
    let root = Directory::new();
    let (first, second, [machine, _]) =
        pair_with_machines(&root.0, 446, Duration::from_millis(300));
    let old = first.status().checkpoint;
    let old_name = root
        .0
        .join("raft-1/images")
        .join(raft_store::images::name(old.index, old.term));
    *machine.pause_retirement.lock() = Some(Box::new(move |_| fs::remove_file(old_name).unwrap()));
    let write = first.propose(first.status().term, b"row".to_vec()).unwrap();
    assert_eq!(write.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    let current = first.checkpoint().unwrap();
    until(|| first.status().failure.is_some());
    let status = first.status();
    assert!(status
        .failure
        .as_ref()
        .unwrap()
        .contains("retiring checkpoint"));
    assert!(!status.is_leader);
    assert!(first.propose(status.term, b"fenced".to_vec()).is_err());
    first.shutdown();
    second.shutdown();
    let cfg = config(&root.0, status.group, 1, &status.membership.voters, false);
    let reopened = Host::start(cfg, machine.clone()).unwrap();
    assert_eq!(reopened.status().checkpoint, current);
    assert_eq!(machine.bytes(), b"row");
    reopened.shutdown();
}

#[test]
fn promoted_voter_probes_its_own_newer_checkpoint_without_a_term_change() {
    let root = Directory::new();
    let (first, second, machine) = pair(&root.0, 431, Duration::from_secs(3));
    let status = first.status();
    let cut = status.checkpoint;
    let (heartbeat, paused, resume) = pause();
    let (hold, held, release) = pause();
    let (probe, probing, proceed) = pause();
    let (confirm, confirming, deliver) = pause();
    first.set_replication_hook(move |_, generation, rpc, reply| {
        if let ReplicationRpc::Append {
            previous, entries, ..
        } = rpc
        {
            if generation == status.membership.index && reply {
                if entries == 0 {
                    heartbeat();
                } else {
                    hold();
                }
            }
            if generation > status.membership.index && previous.index == cut.index + 1 {
                if reply {
                    confirm();
                } else {
                    probe();
                }
            }
        }
        true
    });
    // The learner accepts a committed row and locally compacts it before
    // the leader learns of the append. The old worker's reply is now stale.
    wait_for_worker(&paused);
    let row = first.propose(status.term, b"before".to_vec()).unwrap();
    assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    assert_eq!(row.position.index, cut.index + 1);
    resume.send(()).unwrap();
    wait_for_worker(&held);
    until(|| second.status().applied == row.position);
    assert_eq!(second.checkpoint().unwrap(), row.position);
    assert_eq!(learner(&first).matched, cut.index);
    let promote = first
        .change_membership(status.term, MembershipChange::Promote(2))
        .unwrap();
    until(|| promote.is_committed());
    release.send(()).unwrap();
    wait_for_worker(&probing);
    assert_eq!(first.voter_match_index(2), Some(cut.index));
    let tail = first.propose(status.term, b"-after".to_vec()).unwrap();
    assert!(!tail.is_committed());
    proceed.send(()).unwrap();
    wait_for_worker(&confirming);
    assert_eq!(first.voter_match_index(2), Some(cut.index));
    assert!(!tail.is_committed());
    deliver.send(()).unwrap();
    assert_eq!(tail.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    assert_eq!(first.voter_match_index(2), Some(tail.position.index));
    until(|| machine.bytes() == b"before-after");
    assert_eq!(first.status().term, status.term);
    assert_eq!(first.status().checkpoint, cut);
    assert_eq!(second.status().checkpoint, row.position);
    assert!(second.status().membership.is_voter(2));
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_learner_that_catches_up_during_transfer_rechecks_the_prefix_at_begin() {
    let root = Directory::new();
    let (first, second, machine) = pair(&root.0, 447, Duration::from_secs(3));
    let status = first.status();
    let old = second.status().checkpoint;
    let (heartbeat, paused, resume) = pause();
    let (append, appending, send_append) = pause();
    let (finish, finishing, send_finish) = pause();
    let (retry, retrying, send_retry) = pause();
    let finished = AtomicBool::new(false);
    let (next, request) = mpsc::channel();
    first.set_replication_hook(move |peer, generation, rpc, reply| {
        if peer != 2 {
            return true;
        }
        if generation == status.membership.index {
            if let ReplicationRpc::Append {
                entries,
                commit,
                previous,
            } = rpc
            {
                if reply && entries == 0 {
                    heartbeat();
                } else if !reply && entries == 1 && commit == previous.index + 1 {
                    append();
                }
            }
        } else if finished.load(Ordering::SeqCst) && !reply {
            let _ = next.send(rpc);
            retry();
        } else if matches!(rpc, ReplicationRpc::Finish(_)) {
            if reply {
                finished.store(true, Ordering::SeqCst);
            } else {
                finish();
            }
        }
        true
    });
    // Require an Append that commits this row on receipt.
    wait_for_worker(&paused);
    let row = first.propose(status.term, b"covered".to_vec()).unwrap();
    assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    resume.send(()).unwrap();
    wait_for_worker(&appending);
    assert_eq!(first.checkpoint().unwrap(), row.position);
    // The new generation offers the compacted cut. Then the retired
    // worker delivers the same row between the last chunk and Finish.
    let new = change(&first, MembershipChange::AddLearner(peers(3)[2].clone()));
    assert_eq!(new.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    wait_for_worker(&finishing);
    send_append.send(()).unwrap();
    until(|| second.status().applied == row.position);
    assert_eq!(second.status().checkpoint, old);
    send_finish.send(()).unwrap();
    wait_for_worker(&retrying);
    let next = request.recv().unwrap();
    assert!(
        matches!(next, ReplicationRpc::Begin(p) if p == row.position),
        "{next:?}"
    );
    let progress = || *first.status().learners.iter().find(|p| p.id == 2).unwrap();
    assert!(progress().matched < row.position.index);
    send_retry.send(()).unwrap();
    until(|| progress().ready && second.status().applied == new.position);
    assert_eq!(second.status().checkpoint, old);
    assert_eq!(machine.bytes(), b"covered");
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_retired_snapshots_finish_cannot_consume_the_next_workers_stage() {
    retired_finish(false);
}

#[test]
fn a_blank_learner_requires_a_new_image_if_membership_changes_during_transfer() {
    retired_finish(true);
}

fn retired_finish(blank: bool) {
    let root = Directory::new();
    let all = peers(3);
    let start = |group, node| {
        let mut cfg = config(&root.0, group, node, &all, true);
        cfg.peers = all[..1].to_vec();
        cfg.election_timeout = Duration::from_secs(3);
        Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap()
    };
    let first = start(432, 1);
    let second = start(first.status().group, 2);
    first.campaign().unwrap();
    until(|| first.status().is_leader);
    second.set_isolated(blank);
    let old = change(&first, MembershipChange::AddLearner(all[1].clone()));
    assert_eq!(old.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    if !blank {
        // An established learner can receive the same cut from both workers.
        // A blank one must first see the current list in an authorized image.
        until(|| learner(&first).ready);
        second.set_isolated(true);
        let row = first
            .propose(first.status().term, b"covered".to_vec())
            .unwrap();
        assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        assert_eq!(first.checkpoint().unwrap(), row.position);
    }
    let (hold_old, old_held, release_old) = pause();
    let (hold_new, new_held, release_new) = pause();
    let (notify, done) = mpsc::channel();
    let first_generation = AtomicU64::new(0);
    let original = AtomicU64::new(0);
    first.set_replication_hook(move |peer, generation, rpc, reply| {
        if peer != 2 {
            return true;
        }
        match rpc {
            ReplicationRpc::Finish(p) if !reply && first_generation.load(Ordering::SeqCst) == 0 => {
                first_generation.store(generation, Ordering::SeqCst);
                original.store(p.index, Ordering::SeqCst);
                hold_old();
            }
            ReplicationRpc::Begin(p)
                if reply
                    && generation > first_generation.load(Ordering::SeqCst)
                    && first_generation.load(Ordering::SeqCst) > 0 =>
            {
                if blank {
                    // A rejected Begin at the old cut cannot stage anything.
                    if p.index >= generation {
                        assert!(p.index > original.load(Ordering::SeqCst));
                        hold_new();
                    }
                } else {
                    assert_eq!(p.index, original.load(Ordering::SeqCst));
                    hold_new();
                }
            }
            ReplicationRpc::Finish(_)
                if reply && generation == first_generation.load(Ordering::SeqCst) =>
            {
                let _ = notify.send(());
            }
            _ => {}
        }
        true
    });
    second.set_isolated(false);
    wait_for_worker(&old_held);
    let new = change(&first, MembershipChange::AddLearner(all[2].clone()));
    assert_eq!(new.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    wait_for_worker(&new_held);
    release_old.send(()).unwrap();
    wait_for_worker(&done);
    release_new.send(()).unwrap();
    assert!(second.status().failure.is_none(), "{:?}", second.status());
    until(|| second.status().failure.is_some() || second.status().applied == new.position);
    assert!(second.status().failure.is_none(), "{:?}", second.status());
    assert_eq!(second.status().membership, first.status().membership);
    if blank {
        assert_eq!(second.status().checkpoint, new.position);
    }
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_low_local_proposal_limit_does_not_reject_replicated_commands() {
    let root = Directory::new();
    let all = peers(2);
    let start = |group, node, max| {
        let mut cfg = config(&root.0, group, node, &all, true);
        cfg.peers = all[..1].to_vec();
        cfg.election_timeout = Duration::from_secs(3);
        cfg.max_command_bytes = max;
        Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap()
    };
    let first = start(433, 1, raft_host::MAX_COMMAND_BYTES);
    let second = start(first.status().group, 2, 1024);
    first.campaign().unwrap();
    until(|| first.status().is_leader);
    let addition = change(&first, MembershipChange::AddLearner(all[1].clone()));
    assert_eq!(
        addition.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| learner(&first).ready);
    let term = first.status().term;
    assert!(matches!(
        second.propose(term, vec![0; 1025]),
        Err(AdmissionError::TooLarge)
    ));
    let promote = change(&first, MembershipChange::Promote(2));
    assert_eq!(
        promote.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    let row = first.propose(term, vec![7; 2048]).unwrap();
    assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| second.status().applied == row.position);
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_delayed_confirmation_retains_the_match_but_requires_a_fresh_probe() {
    let root = Directory::new();
    let timeout = Duration::from_millis(300);
    let (first, second, _) = pair(&root.0, 434, timeout);
    let (hold, held, release) = pause();
    first.set_replication_hook(move |_, _, rpc, reply| {
        if reply && matches!(rpc, ReplicationRpc::Append { entries: 1, .. }) {
            hold();
        }
        true
    });
    let term = first.status().term;
    let row = first.propose(term, b"row".to_vec()).unwrap();
    wait_for_worker(&held);
    second.set_isolated(true);
    std::thread::sleep(timeout + Duration::from_millis(20));
    release.send(()).unwrap();
    until(|| learner(&first).matched == row.position.index);
    let refusal = first
        .change_membership(term, MembershipChange::Promote(2))
        .err();
    assert!(
        matches!(refusal, Some(AdmissionError::LearnerNotCaughtUp(s))
        if s.offline && !s.ready && s.entries_behind == 0),
        "{refusal:?}"
    );
    second.set_isolated(false);
    until(|| learner(&first).ready);
    first.shutdown();
    second.shutdown();
}

#[test]
fn repeatedly_lost_multi_entry_batches_shrink_and_recover_for_learners_and_voters() {
    let root = Directory::new();
    let (first, second, _) = pair(&root.0, 435, Duration::from_secs(3));
    let term = first.status().term;
    for voter in [false, true] {
        if voter {
            let p = change(&first, MembershipChange::Promote(2));
            assert_eq!(p.wait(Duration::from_secs(5)), ProposalStatus::Applied);
            until(|| second.status().membership.is_voter(2));
            keep_follower(&second);
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sizes = seen.clone();
        let slow = Arc::new(AtomicBool::new(true));
        let restricted = slow.clone();
        let (pause_idle, idle, resume) = pause();
        first.set_replication_hook(move |_, _, rpc, reply| {
            if let ReplicationRpc::Append { entries, .. } = rpc {
                if reply && entries == 0 {
                    pause_idle();
                }
                if !reply && entries > 0 {
                    sizes.lock().push(entries);
                    return entries == 1 || !restricted.load(Ordering::SeqCst);
                }
            }
            true
        });
        wait_for_worker(&idle);
        let write = || {
            for i in 0..15 {
                first.propose(term, vec![i]).unwrap();
            }
            first.propose(term, vec![15]).unwrap()
        };
        let tail = write();
        // All writes are queued while the link is unavailable. A size-dependent
        // timeout then persists even though single entries can be delivered.
        resume.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        until(|| {
            second.status().applied.index >= tail.position.index || Instant::now() >= deadline
        });
        assert_eq!(second.status().applied, tail.position, "{:?}", seen.lock());
        assert!(seen.lock().iter().filter(|n| **n > 1).count() >= 2);
        slow.store(false, Ordering::SeqCst);
        second.set_isolated(true);
        seen.lock().clear();
        let next = write();
        second.set_isolated(false);
        until(|| second.status().applied.index >= next.position.index);
        assert!(seen.lock().iter().any(|&n| n > 1), "{:?}", seen.lock());
    }
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_full_voter_can_confirm_an_election_entry_batched_with_a_new_write() {
    let root = Directory::new();
    let voters = peers(2);
    let open = |create| {
        [1, 2].map(|id| {
            let mut cfg = config(&root.0, 460, id, &voters, create);
            cfg.election_timeout = Duration::from_secs(3);
            let host = Host::start(cfg, Machine::open(root.0.join(format!("app-{id}")))).unwrap();
            if id == 2 {
                // Only the leader with the shorter prefix can admit the tail.
                keep_follower(&host);
            }
            host
        })
    };
    let [first, second] = open(true);
    first.campaign().unwrap();
    until(|| first.status().is_leader);
    let term = first.status().term;
    first.set_checkpoint_bytes(64 << 10).unwrap();
    let prefix = first.propose(term, vec![7; 32 << 10]).unwrap();
    assert_eq!(prefix.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| second.status().applied == prefix.position);
    // Only the leader cuts the prefix. Losing the next reply leaves both
    // journals with the same uncommitted write, but only the voter is full.
    assert_eq!(first.checkpoint().unwrap(), prefix.position);
    first.set_replication_hook(|_, _, _, reply| !reply);
    let inherited = first
        .propose(term, vec![8; (1 << 20) + (48 << 10)])
        .unwrap();
    until(|| second.status().log.full());
    assert!(!first.status().log.full());
    assert_eq!(first.status().committed, prefix.position);
    assert!(!inherited.is_committed());
    first.shutdown();
    second.shutdown();
    drop((first, second));

    let [first, second] = open(false);
    let (lose, sent, release) = pause();
    let initial = AtomicBool::new(true);
    let (offers, attempts) = mpsc::channel();
    first.set_replication_hook(move |_, _, rpc, reply| {
        if let ReplicationRpc::Append {
            previous, entries, ..
        } = rpc
        {
            if !reply && entries > 0 {
                if initial.swap(false, Ordering::SeqCst) {
                    lose();
                    return false;
                }
                let (resume, held) = mpsc::channel();
                if offers.send((previous, entries, resume)).is_ok() {
                    let _ = held.recv_timeout(Duration::from_secs(15));
                }
            }
        }
        true
    });
    first.campaign().unwrap();
    wait_for_worker(&sent);
    let term = first.status().term;
    let before = first.voter_match_index(2).unwrap();
    let retained = second.status().log.retained_bytes;
    let tail = first.propose(term, b"new term".to_vec()).unwrap();
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let next = || {
        attempts
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
    };
    let (previous, entries, send) = next();
    assert_eq!((previous, entries), (inherited.position, 2));
    send.send(()).unwrap();
    let mut retry = next();
    if retry.1 == 2 {
        // A timeout can hide the pressure reply. Hold the identical retry
        // until the voter has saved the no-op. Two consecutive misses also
        // shrink a batch, which would bypass the pressure path under test.
        assert_eq!(retry.0, inherited.position);
        assert_eq!(first.voter_match_index(2), Some(before));
        let status = first.status();
        assert_eq!(status.committed, prefix.position);
        assert!(
            status
                .peer_errors
                .get(&2)
                .is_some_and(|s| s.contains("SRPC response unavailable")),
            "{status:?}"
        );
        while second.status().log.retained_bytes == retained {
            assert!(Instant::now() < deadline, "voter did not save the no-op");
            std::thread::sleep(Duration::from_millis(10));
        }
        retry.2.send(()).unwrap();
        retry = next();
    }
    assert_eq!((retry.0, retry.1), (inherited.position, 1));
    assert_eq!(first.voter_match_index(2), Some(before));
    let stalled = first.status();
    assert!(
        stalled
            .peer_errors
            .get(&2)
            .is_some_and(|s| s.contains("log limit")),
        "{stalled:?}"
    );
    assert_eq!(stalled.committed, prefix.position);
    assert!(first.voter_match_index(2).unwrap() <= inherited.position.index);
    assert!(second.status().log.retained_bytes > retained);
    // The full voter saved the no-op, but its pressure response did not
    // acknowledge it. A shorter retry must commit it to unblock the cut.
    drop(attempts);
    retry.2.send(()).unwrap();
    assert_eq!(
        tail.wait(Duration::from_secs(5)),
        ProposalStatus::Applied,
        "leader {:?}, follower {:?}",
        first.status(),
        second.status()
    );
    until(|| second.status().applied == tail.position);
    assert!(second.status().checkpoint.index >= inherited.position.index);
    assert_eq!(first.status().term, term);
    first.shutdown();
    second.shutdown();
}

fn two_voters_and_learner(root: &Path, group: u64) -> [Host; 3] {
    two_voters_with_machine(root, group).0
}

fn two_voters_with_machine(root: &Path, group: u64) -> ([Host; 3], Arc<Machine>) {
    let all = peers(3);
    let machines = [1, 2, 3].map(|node| Machine::open(root.join(format!("app-{node}"))));
    let hosts = [1, 2, 3].map(|node| {
        let mut cfg = config(root, group, node, &all, true);
        cfg.peers = all[..2].to_vec();
        cfg.election_timeout = Duration::from_secs(3);
        let host = Host::start(cfg, machines[node as usize - 1].clone()).unwrap();
        // These tests need node 1 to send the initial admission image and
        // the subsequent batches, even if saving the admission itself stalls.
        if node == 2 {
            keep_follower(&host);
        }
        host
    });
    hosts[0].campaign().unwrap();
    until(|| hosts[0].status().is_leader);
    let addition = change(&hosts[0], MembershipChange::AddLearner(all[2].clone()));
    assert_eq!(
        addition.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| learner(&hosts[0]).ready);
    (hosts, machines[0].clone())
}

#[test]
fn promotion_waits_for_a_new_majority_that_can_elect_after_leader_loss() {
    elect_after_promotion(false);
    elect_after_promotion(true);
}

fn elect_after_promotion(joiner_confirms: bool) {
    let root = Directory::new();
    let [leader, survivor, joining] = two_voters_and_learner(&root.0, 436);
    let term = leader.status().term;
    let before = leader.status().committed.index;
    // Let B save P but hide all commit notices, even the best-effort one
    // on the retired worker. C is still a nonvoter and knows nothing of P.
    joining.set_isolated(true);
    let lost = Arc::new(AtomicBool::new(true));
    let suppress = lost.clone();
    leader.set_replication_hook(move |peer, _, rpc, reply| {
        reply
            || (!suppress.load(Ordering::SeqCst) && peer == if joiner_confirms { 3 } else { 2 })
            || !matches!(rpc, ReplicationRpc::Append {commit, ..} if commit > before)
    });
    let promotion = leader
        .change_membership(term, MembershipChange::Promote(3))
        .unwrap();
    until(|| leader.status().applied == promotion.position);
    assert!(promotion.is_committed());
    assert_eq!(survivor.status().membership.voters.len(), 2);
    assert_eq!(joining.status().membership.voters.len(), 2);
    assert_eq!(leader.status().membership_confirmed, 1);
    assert_eq!(
        promotion.wait(Duration::from_millis(150)),
        ProposalStatus::Committed
    );
    lost.store(false, Ordering::SeqCst);
    if joiner_confirms {
        joining.set_isolated(false);
    }
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    assert_eq!(leader.status().membership_confirmed, 2);
    leader.shutdown();
    survivor.defer_election(Instant::now(), false).unwrap();
    let (candidate, other) = if joiner_confirms {
        (&joining, &survivor)
    } else {
        (&survivor, &joining)
    };
    assert!(candidate.status().membership.is_voter(3));
    assert!(!other.status().membership.is_voter(3));
    joining.set_isolated(false);
    candidate.campaign().unwrap();
    until(|| candidate.status().is_leader);
    let row = candidate
        .propose(candidate.status().term, b"after".to_vec())
        .unwrap();
    assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| other.status().applied == row.position);
    survivor.shutdown();
    joining.shutdown();
}

#[test]
fn promotion_confirmation_covers_a_later_write_saved_in_the_old_batch() {
    let root = Directory::new();
    let [leader, old, joining] = two_voters_and_learner(&root.0, 441);
    let term = leader.status().term;
    let gap = stage_gap(&leader, &joining, || {
        let gap = leader.propose(term, vec![1; 2 << 20]).unwrap();
        assert_eq!(gap.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        until(|| old.status().applied == gap.position);
        gap
    });
    assert_eq!(learner(&leader).bytes_behind, 2 << 20);
    let before = gap.position.index;
    let promotion_index = before + 1;
    let write_index = promotion_index + 1;
    let (idle, waiting, send) = pause();
    let (tail, held, resume) = pause();
    leader.set_replication_hook(move |peer, _, rpc, reply| {
        if let ReplicationRpc::Append {
            previous,
            commit,
            entries,
        } = rpc
        {
            if peer == 2 {
                if !reply && commit > before {
                    return false; // B never learns that the change committed.
                }
                if reply && entries == 0 {
                    idle();
                }
            } else if !reply && entries > 0 && previous.index + entries as u64 >= write_index {
                // Lost replies can split the gap from P, then batch P with
                // the write. Refuse that batch until the retry sends P alone.
                // Also keep every retry of the later proposal out of C's log.
                if previous.index != promotion_index || entries != 1 {
                    return false;
                }
                tail();
            }
        }
        true
    });
    wait_for_worker(&waiting);
    // A may have checkpointed the initial prefix to admit C. Compare
    // growth from the gap, not the two journals' total sizes.
    let leader_bytes = leader.status().log.retained_bytes;
    let old_bytes = old.status().log.retained_bytes;
    let promote = leader
        .change_membership(term, MembershipChange::Promote(3))
        .unwrap();
    let write = leader.propose(term, vec![2; 3 << 20]).unwrap();
    assert_eq!(promote.position.index, promotion_index);
    assert_eq!(write.position.index, write_index);
    // B saves P and the write in one batch. Two lost replies can leave A
    // with only an acknowledgement of P on a shorter retry. Check B's
    // saved log before letting C help, even in that case.
    let batch_bytes = leader.status().log.retained_bytes - leader_bytes;
    assert!(batch_bytes > 3 << 20);
    let write_by = Instant::now() + Duration::from_secs(5);
    send.send(()).unwrap();
    until(|| {
        assert!(
            Instant::now() < write_by,
            "old voter did not save the batch"
        );
        promote.is_committed() && old.status().log.retained_bytes == old_bytes + batch_bytes
    });
    assert_eq!(old.status().applied, gap.position);
    let acknowledged = leader.voter_match_index(2);
    if acknowledged == Some(write_index) {
        assert_eq!(write.wait_until(write_by), ProposalStatus::Applied);
    } else {
        assert_eq!(acknowledged, Some(promotion_index));
        assert!(!write.is_committed());
    }
    // C can fit the gap and P, but needs the write to win B's vote.
    joining.set_isolated(false);
    wait_for_worker(&held);
    assert_eq!(old.status().membership.voters.len(), 2);
    assert_eq!(joining.status().membership.index, promote.position.index);
    assert_eq!(leader.voter_match_index(3), Some(promote.position.index));
    assert_eq!(
        leader.status().membership_confirmation_index,
        write.position.index
    );
    assert_eq!(leader.status().membership_confirmed, 1);
    assert_eq!(promote.status(), ProposalStatus::Committed);
    assert_eq!(
        promote.wait(Duration::from_millis(100)),
        ProposalStatus::Committed
    );
    // The 3 MiB write and the later proposal must not fit in one 4 MiB retry.
    let later = leader.propose(term, vec![3; 2 << 20]).unwrap();
    if acknowledged == Some(promotion_index) {
        assert!(
            Instant::now() < write_by,
            "write deadline expired before C resumed"
        );
    }
    let confirm_by = Instant::now() + Duration::from_secs(5);
    resume.send(()).unwrap();
    assert_eq!(write.wait_until(write_by), ProposalStatus::Applied);
    assert_eq!(promote.wait_until(confirm_by), ProposalStatus::Applied);
    assert!(!later.is_committed());
    assert_eq!(
        leader.status().membership_confirmation_index,
        write.position.index
    );
    assert_eq!(leader.status().membership_confirmed, 2);
    leader.shutdown();
    old.defer_election(Instant::now(), false).unwrap();
    // B still knows only the old voters. If its vote reply is lost, let C
    // campaign again as soon as the previous election finishes.
    until(|| {
        joining.campaign().unwrap();
        joining.status().is_leader
    });
    let after = joining.propose(joining.status().term, vec![4]).unwrap();
    assert_eq!(after.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| old.status().applied == after.position);
    joining.shutdown();
    old.shutdown();
}

#[test]
fn a_new_leader_may_commit_an_inherited_promotion_while_the_learner_is_offline() {
    let root = Directory::new();
    let all = peers(4);
    let [first, next, other, joining] = [1, 2, 3, 4].map(|node| {
        let mut cfg = config(&root.0, 440, node, &all, true);
        cfg.peers = all[..3].to_vec();
        cfg.election_timeout = Duration::from_secs(3);
        Host::start(cfg, Machine::open(root.0.join(format!("app-{node}")))).unwrap()
    });
    first.campaign().unwrap();
    until(|| first.status().is_leader);
    let add = change(&first, MembershipChange::AddLearner(all[3].clone()));
    assert_eq!(add.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    until(|| {
        learner(&first).ready
            && next.status().membership.index == add.position.index
            && other.status().membership.index == add.position.index
    });
    // B saves the promotion, but A never learns that. C and the learner
    // receive neither the entry nor a commit notice from A.
    joining.set_isolated(true);
    let (hold, saved, release) = pause();
    let previous = add.position;
    first.set_replication_hook(move |peer, _, rpc, reply| {
        if peer != 2 {
            return false;
        }
        if reply && matches!(rpc, ReplicationRpc::Append { previous: p, entries: 1, .. } if p == previous) {
            hold();
            return false;
        }
        true
    });
    let promoted = first
        .change_membership(first.status().term, MembershipChange::Promote(4))
        .unwrap();
    wait_for_worker(&saved);
    assert!(!promoted.is_committed());
    first.set_isolated(true);
    release.send(()).unwrap();
    first.shutdown();
    assert_eq!(promoted.status(), ProposalStatus::Unknown);
    // B can elect and commit its no-op with C in the old configuration.
    // It never obtained a current-term readiness observation from node 4.
    next.campaign().unwrap();
    until(|| next.status().membership.index == promoted.position.index);
    assert!(next.status().term > promoted.position.term);
    assert!(next.status().membership.is_voter(4));
    assert_eq!(joining.status().membership.index, previous.index);
    assert!(next.status().membership_confirmed < 3);
    joining.set_isolated(false);
    until(|| next.status().membership_confirmed == 3);
    next.shutdown();
    other.shutdown();
    joining.shutdown();
}

#[test]
fn a_pending_removal_or_a_promotion_through_a_confirmed_cut_allows_checkpointing() {
    for (i, request) in [MembershipChange::Remove(3), MembershipChange::Promote(3)]
        .into_iter()
        .enumerate()
    {
        let root = Directory::new();
        let [leader, voter, joining] = two_voters_and_learner(&root.0, 437 + i as u64);
        let term = leader.status().term;
        let row = leader.propose(term, b"present".to_vec()).unwrap();
        assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        until(|| learner(&leader).matched == row.position.index);
        voter.set_isolated(true);
        let change = leader.change_membership(term, request).unwrap();
        let result = leader.checkpoint();
        assert!(!change.is_committed());
        voter.set_isolated(false);
        assert_eq!(result.unwrap(), row.position);
        assert_eq!(change.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        leader.shutdown();
        voter.shutdown();
        joining.shutdown();
    }
}

#[test]
fn one_outbound_window_covers_voters_and_learners_but_still_sends_heartbeats() {
    let root = Directory::new();
    let [leader, voter, joining] = two_voters_and_learner(&root.0, 439);
    let term = leader.status().term;
    let old = leader.status().committed.index;
    let (events, observed) = mpsc::channel();
    let release = Arc::new(AtomicBool::new(false));
    let ready = release.clone();
    leader.set_replication_hook(move |peer, _, rpc, reply| {
        if !reply {
            if let ReplicationRpc::Append {
                previous, entries, ..
            } = rpc
            {
                if entries > 0 {
                    let _ = events.send((peer, true));
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !ready.load(Ordering::SeqCst) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    return false;
                } else if previous.index > old {
                    let _ = events.send((peer, false));
                }
            }
        }
        true
    });
    // Each legal command is just over 32 MiB. A 64 MiB group-wide window
    // can only hold one copy at a time, regardless of the peer type.
    let row = leader
        .propose(term, vec![7; raft_host::MAX_COMMAND_BYTES])
        .unwrap();
    let mut payloads = std::collections::BTreeSet::new();
    let mut contacts = std::collections::BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while payloads.len() + contacts.len() < 2 && Instant::now() < deadline {
        if let Ok((peer, has_data)) = observed.recv_timeout(Duration::from_millis(100)) {
            if has_data {
                payloads.insert(peer);
            } else {
                contacts.insert(peer);
            }
        }
    }
    release.store(true, Ordering::SeqCst);
    assert_eq!(
        payloads.len(),
        1,
        "data to {payloads:?}, heartbeats to {contacts:?}"
    );
    assert_eq!(contacts.len(), 1);
    assert!(contacts.is_disjoint(&payloads));
    assert!(!row.is_committed());
    // The permit follows the worker and rotates to the other peer on loss.
    let deadline = Instant::now() + Duration::from_secs(5);
    while payloads.len() < 2 && Instant::now() < deadline {
        if let Ok((peer, true)) = observed.recv_timeout(Duration::from_millis(100)) {
            payloads.insert(peer);
        }
    }
    assert_eq!(payloads.len(), 2);
    leader.shutdown();
    voter.shutdown();
    joining.shutdown();
}

#[path = "promotion_checkpoints.rs"]
mod checkpoints;
