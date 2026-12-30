//! Exercise both sides of promotion admission with automatic cuts enabled.
use super::*;

fn defer_cut(
    leader: &Host,
    joining: &Host,
    machine: &Machine,
    timeout: Duration,
) -> (Position, Position, Instant) {
    leader
        .set_promotion_limits(PromotionLimits {
            max_entries: 0,
            max_bytes: 0,
        })
        .unwrap();
    let id = joining.status().node;
    until(|| {
        leader
            .status()
            .learners
            .iter()
            .any(|p| p.id == id && p.ready)
    });
    let before = leader.status();
    // Hold the application reply after the setting has been saved. Neither
    // journal nor application I/O should consume the promotion wait itself.
    let (hold, applied, release) = pause();
    let deadline = std::thread::scope(|scope| {
        let setter = stage_gap(leader, joining, || {
            let row = leader.propose(before.term, b"retained".to_vec()).unwrap();
            assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
            *machine.pause_apply_reply.lock() = Some(Box::new(move |_| hold()));
            let setter = scope.spawn(|| leader.set_checkpoint_bytes(1));
            wait_for_worker(&applied);
            setter
        });
        let deadline = Instant::now() + timeout;
        let refused = leader.change_membership_before(
            before.term,
            before.membership.index,
            MembershipChange::Promote(id),
            deadline,
        );
        assert!(matches!(refused, Err(AdmissionError::LearnerNotCaughtUp(p))
            if !p.offline && p.entries_behind > 0 && !p.snapshot_required));
        release.send(()).unwrap();
        setter.join().unwrap().unwrap();
        deadline
    });
    let due = leader.status();
    assert!(Instant::now() < deadline && due.log.due());
    assert_eq!(due.log.checkpoint_bytes, 1);
    assert_eq!(due.checkpoint, before.checkpoint);
    assert!(!due.log.checkpointing);
    (before.checkpoint, due.applied, deadline)
}

#[test]
fn an_abandoned_promotion_wait_releases_the_automatic_cut() {
    let root = Directory::new();
    let (first, second, [machine, _]) = pair_with_machines(&root.0, 456, Duration::from_secs(3));
    let (seal, observed) = mpsc::channel();
    *machine.seal_started.lock() = Some(seal);
    let (_, due, deadline) = defer_cut(&first, &second, &machine, Duration::from_secs(1));
    let started = observed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        started >= deadline,
        "abandoned request lost its retained suffix early"
    );
    until(|| first.status().checkpoint == due);
    assert_eq!(first.status().membership.voters.len(), 1);
    second.set_isolated(false);
    until(|| learner(&first).ready);
    assert_eq!(
        change(&first, MembershipChange::Promote(2)).wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| first.status().checkpoint.index >= first.status().membership.index);
    first.shutdown();
    second.shutdown();
}

#[test]
fn a_second_learner_cannot_force_a_cut_through_a_promotion_wait() {
    let root = Directory::new();
    let (leader, waiting, [machine, _]) = pair_with_machines(&root.0, 459, Duration::from_secs(3));
    let mut all = peers(3);
    let status = leader.status();
    all[0] = status.membership.voters[0].clone();
    all[1] = status.membership.learners[0].clone();
    // Open the blank learner before starting the promotion clock. It
    // cannot request its admission image until the link is restored.
    let mut cfg = config(&root.0, status.group, 3, &all, true);
    cfg.peers = all[..1].to_vec();
    let third = Host::start(cfg, Machine::open(root.0.join("app-3"))).unwrap();
    third.set_isolated(true);
    let add = change(&leader, MembershipChange::AddLearner(all[2].clone()));
    assert_eq!(add.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    assert!(leader.status().checkpoint.index < add.position.index);
    let (seal, observed) = mpsc::channel();
    *machine.seal_started.lock() = Some(seal);
    let (before, due, deadline) = defer_cut(&leader, &waiting, &machine, Duration::from_secs(2));

    // The blank learner needs a new image containing its admission.
    // Its request must respect the same hold as a size-triggered cut.
    third.set_isolated(false);
    until(|| {
        let status = leader.status();
        status
            .peer_errors
            .get(&3)
            .is_some_and(|e| e.contains("full snapshot"))
            || status.log.checkpointing
            || status.checkpoint != before
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_millis(150)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    assert_eq!(leader.status().checkpoint, before);
    assert!(Instant::now() < deadline);
    waiting.set_isolated(false);
    until(|| {
        let s = leader.status();
        s.checkpoint == due
            && third.status().applied == due
            && s.learners.len() == 2
            && s.learners.iter().all(|p| p.matched >= due.index)
    });
    leader.shutdown();
    waiting.shutdown();
    third.shutdown();
}

#[test]
fn a_saved_promotion_releases_the_cut_once_its_learner_has_the_entries() {
    let root = Directory::new();
    let ([leader, old, joining], machine) = two_voters_with_machine(&root.0, 457);
    let (before, due, _) = defer_cut(&leader, &joining, &machine, Duration::from_secs(2));
    old.set_isolated(true);
    leader
        .set_promotion_limits(PromotionLimits::default())
        .unwrap();
    let promotion = leader
        .change_membership(leader.status().term, MembershipChange::Promote(3))
        .unwrap();
    assert!(!promotion.is_committed());
    assert!(matches!(
        leader.checkpoint(),
        Err(raft_host::HostError::Busy(_))
    ));
    assert_eq!(leader.status().checkpoint, before);
    assert!(!leader.status().log.checkpointing);
    joining.set_isolated(false);
    until(|| leader.status().checkpoint == due);
    assert!(learner(&leader).matched >= due.index);
    assert!(!promotion.is_committed());
    old.set_isolated(false);
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| leader.status().checkpoint.index >= promotion.position.index);
    leader.shutdown();
    old.shutdown();
    joining.shutdown();
}

#[test]
fn a_saved_promotion_cannot_starve_a_blank_replacement_of_its_admission_image() {
    let root = Directory::new();
    let ([leader, old, joining], machine) = two_voters_with_machine(&root.0, 460);
    let initial = leader.status();
    let mut peers_at_start = initial.membership.voters.clone();
    peers_at_start.push(initial.membership.learners[0].clone());
    // Force a newer admission generation without a newer checkpoint.
    let add = change(&leader, MembershipChange::AddLearner(peers(4)[3].clone()));
    assert_eq!(add.wait(Duration::from_secs(5)), ProposalStatus::Applied);
    assert!(initial.checkpoint.index < add.position.index);
    until(|| {
        leader
            .status()
            .learners
            .iter()
            .any(|p| p.id == 3 && p.ready)
    });
    let (before, due, _) = defer_cut(&leader, &joining, &machine, Duration::from_secs(2));
    old.set_isolated(true);
    leader
        .set_promotion_limits(PromotionLimits::default())
        .unwrap();
    let promotion = leader
        .change_membership(leader.status().term, MembershipChange::Promote(3))
        .unwrap();
    assert!(!promotion.is_committed());
    assert!(matches!(
        leader.checkpoint(),
        Err(raft_host::HostError::Busy(_))
    ));
    assert_eq!(leader.status().checkpoint, before);
    joining.shutdown();

    // This incarnation cannot accept any retained entry before installing
    // an image that includes the current committed membership.
    let blank = root.0.join("replacement");
    fs::create_dir(&blank).unwrap();
    let mut cfg = config(&blank, initial.group, 3, &peers_at_start, true);
    cfg.peers = initial.membership.voters;
    cfg.election_timeout = Duration::from_secs(3);
    let machine = Machine::open(blank.join("app-3"));
    let replacement = Host::start(cfg, machine.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let s = leader.status();
        if s.checkpoint == due
            && s.learners
                .iter()
                .any(|p| p.id == 3 && p.matched >= due.index)
        {
            break;
        }
        assert!(!promotion.is_committed());
        assert!(
            s.failure.is_none() && Instant::now() < deadline,
            "cannot deliver the new admission image: {s:?}, {:?}",
            replacement.status()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(replacement.status().checkpoint, due);
    assert_eq!(machine.bytes(), b"retained");
    assert!(!promotion.is_committed());
    old.set_isolated(false);
    assert_eq!(
        promotion.wait(Duration::from_secs(5)),
        ProposalStatus::Applied
    );
    until(|| replacement.status().membership.index == promotion.position.index);
    leader.shutdown();
    old.shutdown();
    replacement.shutdown();
}

fn reopen(root: &Path, group: u64, address: String) -> (Host, Arc<Machine>) {
    let founder = Peer {
        id: 1,
        address,
        endpoint: String::new(),
    };
    let mut cfg = config(root, group, 1, &[founder], false);
    cfg.election_timeout = Duration::from_secs(3);
    let machine = Machine::open(root.join("app-1"));
    let host = Host::start(cfg, machine.clone()).unwrap();
    host.campaign().unwrap();
    (host, machine)
}

#[test]
fn restart_at_every_checkpoint_step_before_the_new_majority_confirms() {
    use std::{os::unix::process::ExitStatusExt, process::Command};
    const ROOT: &str = "PROMOTING_FOUNDER_ROOT";
    const ADDRESS: &str = "PROMOTING_FOUNDER_ADDRESS";
    if let Some(path) = std::env::var_os(ROOT) {
        let root = Path::new(&path);
        let group = std::env::var("RAFT_HOST_CRASH_GROUP")
            .unwrap()
            .parse()
            .unwrap();
        let (leader, _) = reopen(root, group, std::env::var(ADDRESS).unwrap());
        until(|| leader.status().is_leader && learner(&leader).ready);
        // Only the promotion crosses the threshold. The old single voter
        // commits it, but no second voter can confirm before this process dies.
        let previous = leader.status();
        leader
            .set_checkpoint_bytes(previous.log.retained_bytes + 64)
            .unwrap();
        until(|| learner(&leader).entries_behind == 0 && learner(&leader).ready);
        let ready = leader.status();
        assert!(!ready.log.due());
        assert_eq!(ready.checkpoint, previous.checkpoint);
        let expected = ready.applied.index + 1;
        fs::write(root.join("promotion"), expected.to_le_bytes()).unwrap();
        until(|| learner(&leader).entries_behind == 0 && learner(&leader).ready);
        leader.set_replication_hook(|_, _, _, _| false);
        let promotion = leader
            .change_membership(ready.term, MembershipChange::Promote(2))
            .unwrap();
        assert_eq!(promotion.position.index, expected);
        panic!(
            "missed checkpoint stop: {:?} {:?}",
            promotion.wait(Duration::from_secs(10)),
            leader.status()
        );
    }
    for point in [
        "checkpoint.before-freeze",
        "checkpoint.frozen",
        "checkpoint.sealed",
        "checkpoint.validated",
        "checkpoint.manifest",
        "checkpoint.synced",
        "image.synced",
        "image.rename",
        "image.dirsync",
        "checkpoint.reference",
        "checkpoint.trimmed",
        "snapshot.authority",
        "checkpoint.receipts",
        "checkpoint.collected",
    ] {
        let root = Directory::new();
        let (founder, learner, machines) = pair_with_machines(&root.0, 458, Duration::from_secs(3));
        let original = founder.status();
        let address = original.membership.voters[0].address.clone();
        let row = founder
            .propose(original.term, point.as_bytes().to_vec())
            .unwrap();
        assert_eq!(row.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        until(|| learner.status().applied == row.position);
        assert!(original.checkpoint.index > 0);
        founder.shutdown();
        drop((founder, machines));
        // The journal writer uses SIGKILL during reference publication.
        // The host uses SIGABRT at its other checkpoint boundaries.
        let (hook, signal, marker) = if point.starts_with("image.") {
            ("MAKO_RAFT_CRASH", 9, format!("crash {point}"))
        } else {
            ("RAFT_HOST_CRASH_POINT", 6, format!("crash point {point}"))
        };
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "promotion::transfers::checkpoints::restart_at_every_checkpoint_step_before_the_new_majority_confirms", "--nocapture"])
            .env(ROOT, &root.0).env(ADDRESS, &address)
            .env(hook, point)
            .env("RAFT_HOST_CRASH_GROUP", original.group.to_string())
            .output().unwrap();
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert_eq!(child.status.signal(), Some(signal), "{point}: {stderr}");
        assert!(stderr.contains(&marker), "{point}: {stderr}");
        let index = u64::from_le_bytes(
            fs::read(root.0.join("promotion"))
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(learner.status().membership, original.membership);
        let (leader, machine) = reopen(&root.0, original.group, address);
        assert!(
            leader.status().membership.is_voter(2),
            "{point}: {:?}",
            leader.status()
        );
        assert_eq!(leader.status().membership.index, index, "{point}");
        assert_eq!(machine.bytes(), point.as_bytes(), "{point}");
        until(|| leader.status().is_leader && leader.status().membership_confirmed == 2);
        assert_eq!(learner.status().membership.index, index);
        let after = leader.propose(leader.status().term, vec![9; 512]).unwrap();
        assert_eq!(after.wait(Duration::from_secs(5)), ProposalStatus::Applied);
        until(|| {
            leader.status().checkpoint.index >= after.position.index
                && learner.status().applied == after.position
        });
        assert_eq!(machine.bytes(), [point.as_bytes(), &[9; 512]].concat());
        assert_eq!(
            read_state(&root.0.join("app-2/state")).unwrap().1,
            machine.bytes()
        );
        leader.shutdown();
        learner.shutdown();
    }
}
