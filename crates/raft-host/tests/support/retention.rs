use super::*;
use raft_host::{HostError, LocalConfig, LocalHost, Proposal, Status};

enum Writer {
    Direct(LocalHost),
    Raft(Host),
}
impl Writer {
    fn open(root: &Path, members: &[Peer], create: bool, machine: Arc<Machine>) -> Self {
        let writer = if members.is_empty() {
            Self::Direct(LocalHost::start(LocalConfig {
                group: 162,
                initial_state: [0; 32],
                directory: root.join("log"),
                create,
                sync_writes: true,
            }, machine).unwrap())
        } else {
            Self::Raft(Host::start(config(root, 163, 1, members, create), machine).unwrap())
        };
        until(|| writer.status().is_leader && writer.status().term == writer.status().applied.term);
        writer
    }
    fn status(&self) -> Status {
        match self { Self::Raft(h) => h.status(), Self::Direct(h) => h.status() }
    }
    fn set(&self, bytes: u64) -> Result<(), raft_host::HostError> {
        match self {
            Self::Raft(h) => h.set_checkpoint_bytes(bytes),
            Self::Direct(h) => h.set_checkpoint_bytes(bytes),
        }
    }
    fn propose(&self, data: Vec<u8>) -> Result<Proposal, AdmissionError> {
        let term = self.status().term;
        match self { Self::Raft(h) => h.propose(term, data), Self::Direct(h) => h.propose(term, data) }
    }
    fn write(&self, bytes: &[u8]) -> Position {
        let p = self.propose(bytes.into()).unwrap();
        assert_eq!(p.wait(Duration::from_secs(8)), ProposalStatus::Applied);
        p.position
    }
    fn stop(self) {
        match self { Self::Raft(h) => h.shutdown(), Self::Direct(h) => h.shutdown() }
    }
}

#[test]
fn automatic_checkpoint_applies_suffix_while_sealing_and_replays_both() {
    for members in [vec![], peers(1)] {
        let root = Directory::new();
        let path = root.0.join("app");
        let machine = Machine::open(path.clone());
        let log = Writer::open(&root.0, &members, true, machine.clone());
        let default = if members.is_empty() { 2 << 30 } else { 256 << 20 };
        assert_eq!(log.status().log.checkpoint_bytes, default);
        assert_eq!(log.status().log.hard_limit_bytes, 2 * default);
        assert!(log.set(0).is_err());
        log.set(512).unwrap();
        let (resume, pause) = std::sync::mpsc::channel();
        *machine.pause_seal.lock() = Some(pause);
        let mut data = vec![5; 2048];
        let frozen = log.write(&data);
        until(|| log.status().log.checkpointing && machine.pause_seal.lock().is_none());
        let suffix = log.write(b"concurrent");
        data.extend_from_slice(b"concurrent");
        assert_eq!(machine.bytes(), data);
        assert_eq!(log.status().applied, suffix);
        assert!(log.status().checkpoint.index < frozen.index);
        assert!(log.status().log.checkpointing);
        resume.send(()).unwrap();
        until(|| log.status().checkpoint == frozen && !log.status().log.checkpointing);
        let status = log.status();
        assert_eq!(status.applied_bytes_since_checkpoint, 10);
        assert_eq!(status.log.applied_bytes, 10 + 18);
        assert_eq!(status.log.retained_bytes, 10 + 18);
        log.stop();
        drop(machine);
        // Force reconstruction from just the frozen application and the
        // concurrent suffix. The original setting command is gone too.
        fs::remove_dir_all(&path).unwrap();
        let machine = Machine::open(path);
        let log = Writer::open(&root.0, &members, false, machine.clone());
        assert_eq!(log.status().log.checkpoint_bytes, 512);
        assert_eq!(log.status().applied_bytes_since_checkpoint, 10);
        assert_eq!(machine.bytes(), data);
        // A live control after the checkpoint counts toward truncation,
        // never as application payload, including after a fresh open.
        log.set(8192).unwrap();
        let retained = log.status().log.retained_bytes;
        assert!(retained >= 10 + 18 + 26);
        log.stop();
        drop(machine);
        let machine = Machine::open(root.0.join("app"));
        let log = Writer::open(&root.0, &members, false, machine);
        assert_eq!(log.status().log.checkpoint_bytes, 8192);
        assert_eq!(log.status().applied_bytes_since_checkpoint, 10);
        assert!(log.status().log.retained_bytes >= retained);
        log.stop();
    }
}

#[test]
fn direct_checkpoint_preserves_an_explicit_group_default_on_either_side_of_the_cut() {
    for concurrent in [false, true] {
        let root = Directory::new();
        let path = root.0.join("app");
        let machine = Machine::open(path.clone());
        let Writer::Direct(log) = Writer::open(&root.0, &[], true, machine.clone()) else { unreachable!() };
        let explicit = 256 << 20;
        assert_eq!(log.status().log.checkpoint_bytes, 2 << 30);
        if concurrent {
            let frozen = log.status().applied;
            let (resume, pause) = std::sync::mpsc::channel();
            *machine.pause_seal.lock() = Some(pause);
            let writer = log.clone();
            let cut = std::thread::spawn(move || writer.checkpoint());
            until(|| log.status().log.checkpointing && machine.pause_seal.lock().is_none());
            log.set_checkpoint_bytes(explicit).unwrap();
            assert!(log.status().applied.index > frozen.index);
            resume.send(()).unwrap();
            assert_eq!(cut.join().unwrap().unwrap(), frozen);
        } else {
            // Same unmarked seal as a pre-upgrade checkpoint. There is no
            // surviving setting command to distinguish it from a default.
            log.set_checkpoint_bytes(explicit).unwrap();
            assert_eq!(log.checkpoint().unwrap(), log.status().applied);
        }
        let end = log.status().applied;
        assert_eq!(log.status().log.checkpoint_bytes, explicit);
        log.shutdown();
        drop((log, machine));
        for _ in 0..2 {
            let Writer::Direct(log) = Writer::open(&root.0, &[], false, Machine::open(path.clone())) else { unreachable!() };
            assert_eq!(log.status().applied, end);
            assert_eq!(log.status().log.checkpoint_bytes, explicit);
            assert_eq!(log.checkpoint().unwrap(), end);
            log.shutdown();
        }
    }
}

#[test]
fn failed_checkpoint_stops_growth_and_retries_without_a_new_write() {
    for members in [vec![], peers(1)] {
        let root = Directory::new();
        let machine = Machine::open(root.0.join("app"));
        let log = Writer::open(&root.0, &members, true, machine.clone());
        log.set(4096).unwrap();
        machine.fail_seal.store(true, Ordering::SeqCst);
        let limit = log.status().log.hard_limit_bytes;
        let committed = log.write(&vec![4; limit as usize]);
        until(|| log.status().log.checkpoint_error.is_some());
        let before = log.status();
        assert!(before.stalled.as_deref().unwrap().contains("injected checkpoint seal failure"));
        assert!(before.stalled.as_deref().unwrap().contains("log limit"));
        assert!(before.failure.is_none() && before.log.full());
        for _ in 0..100 {
            assert!(matches!(log.propose(b"excess".to_vec()), Err(AdmissionError::Unavailable(_))));
        }
        assert_eq!(log.status().log.retained_bytes, before.log.retained_bytes);
        assert_eq!(log.status().committed, committed);
        machine.fail_seal.store(false, Ordering::SeqCst);
        until(|| log.status().checkpoint == committed && !log.status().log.checkpointing);
        assert_eq!(log.status().log.retained_bytes, 0);
        assert!(log.status().stalled.is_none());
        assert!(log.status().log.checkpoint_error.is_none());
        log.write(b"resumed");
        assert!(machine.bytes().ends_with(b"resumed"));
        log.stop();
    }
}

#[test]
fn stalled_voter_rejects_new_bytes_then_installs_a_later_checkpoint() {
    let root = Directory::new();
    let members = peers(3);
    let machines: Vec<_> = (1..=3).map(|n| Machine::open(root.0.join(format!("app-{n}")))).collect();
    let hosts: Vec<_> = (0..3).map(|i| {
        Some(Host::start(config(&root.0, 165, i as u16 + 1, &members, true), machines[i].clone()).unwrap())
    }).collect();
    // The large write may outlast the sender's term. Follow the original
    // proposal unless a durable replacement proves it cannot take effect.
    let data = vec![7; (1 << 20) + 65536];
    let (_, mut first) = submit(&hosts, Instant::now() + Duration::from_secs(30), &data);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match decision(&first, deadline) {
            ProposalStatus::Applied => break,
            ProposalStatus::Discarded => {
                assert!(!first.is_committed() && Instant::now() < deadline);
                first = submit(&hosts, deadline, &data).1;
            }
            status => panic!("initial write {:?}: {status:?}", first.position),
        }
    }
    // An intervening election may have added a no-op. Establish one exact
    // common prefix, then keep the same sender and failed sealer throughout
    // the match-index and retained-byte comparisons.
    let current = defer_other_voter(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let prefix = host.read_barrier(host.status().term, Duration::from_secs(10)).unwrap();
    assert!(prefix.index >= first.position.index);
    until(|| hosts.iter().flatten().all(|h| h.status().applied == prefix));
    for machine in &machines {
        assert_eq!(machine.bytes(), data);
    }
    let lag = (current + 1) % 3;
    let voter = hosts[lag].as_ref().unwrap();
    let id = lag as u16 + 1;
    machines[lag].fail_seal.store(true, Ordering::SeqCst);
    let write = |bytes| {
        let p = host.propose(host.status().term, bytes).unwrap();
        applied(&p, &hosts);
        p.position
    };
    // All three have exactly the same prefix when the new limit commits.
    host.set_checkpoint_bytes(4096).unwrap();
    until(|| host.status().checkpoint.index > prefix.index && voter.status().log.checkpoint_error.is_some());
    let blocked = voter.status();
    assert!(blocked.log.full() && blocked.stalled.as_ref().unwrap().contains("log limit"));
    let suffix = write(b"small".to_vec());
    until(|| host.status().peer_errors.get(&id).is_some_and(|s| s.contains("log limit")));
    #[cfg(feature = "test-hooks")]
    assert!(host.voter_match_index(id).unwrap() < suffix.index);
    assert!(voter.status().applied.index < suffix.index);
    assert_eq!(voter.status().log.retained_bytes, blocked.log.retained_bytes);
    let through = write(vec![8; 4096]);
    until(|| {
        let status = voter.status();
        assert!(status.failure.is_none(), "{status:?}");
        status.log.last_installed_snapshot.is_some_and(|p| p.index >= through.index)
            && status.applied.index >= through.index
    });
    assert_eq!(machines[current].bytes(), machines[lag].bytes());
    assert!(!voter.status().log.full());
    assert!(voter.status().log.checkpoint_error.is_none());
    for h in hosts.into_iter().flatten() {
        h.shutdown();
    }
}

#[test]
fn automatic_cuts_repair_a_lagging_voter_by_snapshot_and_replicate_the_limit() {
    let root = Directory::new();
    let members = peers(3);
    let machines: Vec<_> = (1..=3).map(|n| Machine::open(root.0.join(format!("app-{n}")))).collect();
    let open = |i: usize, create| Host::start(
        config(&root.0, 164, i as u16 + 1, &members, create), machines[i].clone()).unwrap();
    let mut hosts: Vec<_> = (0..3).map(|i| Some(open(i, true))).collect();
    let current = leader(&hosts);
    let host = hosts[current].as_ref().unwrap();
    applied(&host.propose(host.status().term, b"common".to_vec()).unwrap(), &hosts);
    until(|| machines.iter().all(|m| m.bytes() == b"common"));
    let offline = (current + 1) % 3;
    assert!(matches!(hosts[offline].as_ref().unwrap().set_checkpoint_bytes(111),
        Err(raft_host::HostError::NotLeader)));
    hosts[offline].take().unwrap().shutdown();
    let host = hosts[leader(&hosts)].as_ref().unwrap();
    host.set_checkpoint_bytes(4096).unwrap();
    let mut cut = 0;
    for n in 0..5 {
        let p = host.propose(host.status().term, vec![n; 4096]).unwrap();
        applied(&p, &hosts);
        cut = p.position.index;
        until(|| hosts.iter().flatten().all(|h| {
            let status = h.status();
            status.log.checkpoint_bytes == 4096 && status.checkpoint.index >= cut
        }));
    }
    let proposal = host.propose(host.status().term, b"suffix".to_vec()).unwrap();
    applied(&proposal, &hosts);
    let data = machines[current].bytes();
    hosts[offline] = Some(open(offline, false));
    until(|| {
        let s = hosts[offline].as_ref().unwrap().status();
        assert!(s.failure.is_none(), "{s:?}");
        s.log.last_installed_snapshot.is_some_and(|p| p.index >= cut)
            && !s.awaiting_snapshot && s.applied.index >= proposal.position.index
    });
    assert_eq!(machines[offline].bytes(), data);
    for h in hosts.into_iter().flatten() {
        assert_eq!(h.status().log.checkpoint_bytes, 4096);
        h.shutdown();
    }
}

#[test]
fn pending_shrink_limits_admission_before_application() {
    let root = Directory::new();
    let voters = peers(2);
    let hosts: Vec<_> = (1..=2).map(|n| {
        Some(Host::start(config(&root.0, 166, n, &voters, true),
            Machine::open(root.0.join(format!("app-{n}")))).unwrap())
    }).collect();
    // Observe both admissions against this paused application and term.
    let host = hosts[defer_other_voter(&hosts)].as_ref().unwrap();
    let term = host.status().term;
    host.read_barrier(term, Duration::from_secs(10)).unwrap();
    let paused = host.pause_application(Duration::from_secs(10)).unwrap();
    let setter = host.clone();
    let shrink = std::thread::spawn(move || setter.set_checkpoint_bytes(4096));
    until(|| host.status().committed.index > paused.position.index);
    assert_eq!(host.status().applied, paused.position);
    let x = host.propose(term, vec![1; 2 << 20]).unwrap();
    let y = host.propose(term, vec![2; 128 << 10]);
    drop(paused);
    shrink.join().unwrap().unwrap();
    assert!(matches!(y, Err(AdmissionError::Unavailable(reason)) if reason.contains("log limit")));
    applied(&x, &hosts);
    until(|| host.status().checkpoint.index >= x.position.index);
    applied(&host.propose(term, b"more".to_vec()).unwrap(), &hosts);
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
}

// Use the term from the same observation as the leader. Only a definite
// rejection permits another admission attempt. Once accepted, follow the
// original Proposal through any elections, including an Unknown status.
fn on_leader<T>(
    hosts: &[Option<Host>],
    deadline: Instant,
    mut attempt: impl FnMut(&Host, u64) -> Result<T, HostError>,
) -> (usize, T) {
    loop {
        if let Some((i, term)) = current_leader(hosts) {
            match attempt(hosts[i].as_ref().unwrap(), term) {
                Ok(value) => return (i, value),
                Err(HostError::NotLeader) => {}
                Err(error) => panic!("leader {} term {term}: {error:?}", i + 1),
            }
        }
        assert!(Instant::now() < deadline, "leader admission timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// A new election appends a no-op and invalidates a former leader's
// in-flight snapshot. Keep observations that depend on a particular
// sender and log prefix in one term. Other voters still vote and replicate.
// Release the holdoff before testing failover or shut down the group.
pub(super) fn defer_other_voter(hosts: &[Option<Host>]) -> usize {
    on_leader(hosts, Instant::now() + Duration::from_secs(30), |host, term| {
        for other in hosts.iter().flatten().filter(|h| !std::ptr::eq(*h, host)) {
            match other.defer_election(Instant::now() + Duration::from_secs(30), false) {
                Err(HostError::Unavailable(_)) if other.status().is_leader => {
                    return Err(HostError::NotLeader);
                }
                result => result?,
            }
        }
        if host.leader_term() != Some(term) {
            return Err(HostError::NotLeader);
        }
        Ok(())
    }).0
}

fn set_limit(hosts: &[Option<Host>], limit: u64) -> (usize, Position) {
    // The setter waits internally. If it loses its term after admission,
    // it can return Unknown without a Proposal we could follow.
    defer_other_voter(hosts);
    on_leader(hosts, Instant::now() + Duration::from_secs(30), |host, _| {
        host.set_checkpoint_bytes(limit)?;
        Ok(host.status().applied)
    })
}

fn submit(hosts: &[Option<Host>], deadline: Instant, data: &[u8]) -> (usize, Proposal) {
    on_leader(hosts, deadline, |host, term| {
        match host.propose(term, data.to_vec()) {
            Ok(proposal) => Ok(proposal),
            Err(AdmissionError::NotLeader { .. }) => Err(HostError::NotLeader),
            Err(error) => panic!("proposal admission failed: {error:?}"),
        }
    })
}

fn decision(proposal: &Proposal, deadline: Instant) -> ProposalStatus {
    let mut result = proposal.wait_until(deadline);
    while result == ProposalStatus::Unknown && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        result = proposal.wait_until(deadline);
    }
    result
}

pub(super) fn wait_applied(proposal: &Proposal, deadline: Instant) {
    assert_eq!(decision(proposal, deadline), ProposalStatus::Applied, "{:?}", proposal.position);
}

// Recreate the two durable cuts produced by versions which admitted X and Y
// while the setting was pending. Both voters have applied L. A saved X and Y,
// B saved either neither or only X, and no acknowledgement advanced commit.
// Use real journal batches to place the crash exactly before each reply.
fn restart_with_inherited_suffix(y_len: usize, follower_has_x: bool) {
    use raft_store::{journal::{encode_command, RocksLog}, Identity, Record};
    use sha2::{Digest, Sha256};

    let root = Directory::new();
    let voters = peers(2);
    let open = |create| (1..=2).map(|n| {
        let machine = Machine::open(root.0.join(format!("app-{n}")));
        let host = Host::start(config(&root.0, 167, n, &voters, create), machine.clone()).unwrap();
        (Some(host), machine)
    }).unzip::<_, _, Vec<_>, Vec<_>>();
    let (hosts, _) = open(true);
    let (a, setting) = set_limit(&hosts, 4096);
    until(|| hosts.iter().flatten().all(|h| h.status().applied == setting));
    for host in hosts.into_iter().flatten() {
        host.shutdown();
    }
    let x = vec![7; 2 << 20];
    let y = vec![8; y_len];
    for i in 0..2 {
        let cfg = config(&root.0, 167, i + 1, &voters, false);
        let mut disk = RocksLog::open_resolved(&cfg.directory, false, true, |saved| {
            let bytes = saved.unwrap();
            let digest = Sha256::digest(bytes);
            Ok((Identity {
                site: u32::from(cfg.node), partition: cfg.group as u32,
                fingerprint: u64::from_be_bytes(digest[..8].try_into().unwrap()),
                format: 0x524c_0001,
            }, bytes.to_vec()))
        }).unwrap();
        let log = &mut disk.journal;
        assert_eq!(log.state.hard.commit, setting.index);
        assert_eq!(log.state.last(), setting.index);
        if i as usize == a || follower_has_x {
            let mut entries = vec![(setting.term, encode_command(Some(&x)))];
            if i as usize == a {
                entries.push((setting.term, encode_command(Some(&y))));
            }
            log.persist(Record { replace_from: Some(setting.index + 1), entries, ..Record::default() }).unwrap();
        }
    }
    let (hosts, machines) = open(false);
    let host = hosts[a].as_ref().unwrap();
    assert!(host.status().log.full());
    host.campaign().unwrap();
    until(|| host.status().is_leader);
    assert!(host.status().term > setting.term);
    let deadline = Instant::now() + Duration::from_secs(10);
    let (_, barrier) = on_leader(&hosts, deadline, |leader, term| {
        leader.read_barrier(term, deadline.saturating_duration_since(Instant::now()))
    });
    assert!(barrier.index >= setting.index + 3);
    until(|| current_leader(&hosts).is_some_and(|(_, term)| {
        hosts.iter().flatten().all(|h| h.status().applied.term == term && !h.status().log.full())
    }));
    assert!(host.status().applied.index >= setting.index + 3);
    set_limit(&hosts, 8 << 20);
    let (_, more) = submit(&hosts, Instant::now() + Duration::from_secs(30), b"after restart");
    applied(&more, &hosts);
    until(|| hosts.iter().flatten().all(|h| h.status().applied == more.position));
    let expected = [x, y, b"after restart".to_vec()].concat();
    for machine in machines {
        assert_eq!(machine.bytes().as_slice(), expected.as_slice());
    }
    for host in hosts.into_iter().flatten() {
        assert_eq!(host.status().log.checkpoint_bytes, 8 << 20);
        host.shutdown();
    }
}

#[test]
fn newest_full_voter_can_campaign_after_restart() {
    restart_with_inherited_suffix(128 << 10, false);
}

#[test]
fn full_voter_accepts_inherited_data_through_election_noop() {
    restart_with_inherited_suffix(1 << 10, true);
}

// Hold a real multi-chunk transfer after its final chunk. While it is in
// flight, advance the committed checkpoint repeatedly. Once released the
// receiver must finish by appending entries after its *first* image.
fn catch_up_during_cuts(learner: bool) {
    let root = Directory::new();
    let peers = peers(3);
    let voters = if learner { &peers[..1] } else { &peers[..] };
    let machines: Vec<_> = (1..=3)
        .map(|n| Machine::open(root.0.join(format!("app-{n}"))))
        .collect();
    let open = |i: usize, create, group| {
        let mut cfg = config(&root.0, group, i as u16 + 1, &peers, create);
        cfg.peers = voters.to_vec();
        Host::start(cfg, machines[i].clone()).unwrap()
    };
    let mut hosts: Vec<_> = (0..voters.len()).map(|i| Some(open(i, true, 167))).collect();
    let initial = leader(&hosts);
    let target = (initial + 1) % 3;
    if learner {
        let host = hosts[initial].as_ref().unwrap();
        applied(
            &change(host, MembershipChange::AddLearner(peers[target].clone())),
            &hosts,
        );
    } else {
        hosts[target].take().unwrap().shutdown();
    }
    // Stopping and restarting the voter can change leadership during setup.
    // Every possible sender must have the large file, and the receiver must
    // obtain it from the first transfer.
    let large = vec![37; 1 << 20];
    for (machine, voter) in machines.iter().zip(&hosts) {
        if voter.is_some() {
            fs::write(machine.path.join("large-file"), &large).unwrap();
        }
    }
    assert!(!machines[target].path.join("large-file").exists());
    set_limit(&hosts, 4096);
    let write = |n| {
        let (sender, p) = submit(&hosts, Instant::now() + Duration::from_secs(30), &[n; 8192]);
        wait_applied(&p, Instant::now() + Duration::from_secs(8));
        let host = hosts[sender].as_ref().unwrap();
        until(|| host.status().checkpoint == p.position && !host.status().log.checkpointing);
        (sender, p.position)
    };
    let (creator, first) = write(0);
    let (resume, pause) = std::sync::mpsc::channel();
    *machines[target].pause_validation.lock() = Some(pause);
    let current = defer_other_voter(&hosts);
    let receiving = open(target, learner, hosts[creator].as_ref().unwrap().status().group);
    until(|| machines[target].pause_validation.lock().is_none());
    assert_eq!(receiving.status().log.receiving_snapshot, Some(first));
    let host = hosts[current].as_ref().unwrap();
    assert_eq!(host.status().checkpoint, first);
    // The first gap crosses the 64-entry capture boundary while remaining
    // below the next automatic cut until the large command arrives.
    // Keep a steady stream of proposals in flight. Check every position
    // and give the entire stream one application deadline.
    let deadline = Instant::now() + Duration::from_secs(8);
    let pending: Vec<_> = (0..65)
        .map(|_| submit(&hosts, deadline, &[19]).1)
        .collect();
    assert!(pending[0].position.index > first.index);
    for (offset, p) in pending.iter().enumerate() {
        assert_eq!(p.position.index, pending[0].position.index + offset as u64);
        wait_applied(p, deadline);
    }
    assert_eq!(host.status().checkpoint, first);
    let mut expected = vec![0; 8192];
    expected.extend([19; 65]);
    let mut end = first;
    for n in 1..=4 {
        end = write(n).1;
        expected.extend([n; 8192]);
    }
    resume.send(()).unwrap();
    until(|| {
        let status = receiving.status();
        assert!(status.failure.is_none(), "{status:?}");
        status.applied.index >= end.index
    });
    assert_eq!(receiving.status().log.last_installed_snapshot, Some(first));
    assert_eq!(machines[target].bytes(), machines[current].bytes());
    assert_eq!(machines[target].bytes(), expected);
    assert!(fs::read(machines[target].path.join("large-file")).unwrap() == large);
    let journal = root.0.join(format!("raft-{}", current + 1));
    until(|| {
        ["checkpoints", "images"]
            .iter()
            .all(|d| fs::read_dir(journal.join(d)).unwrap().count() == 1)
    });
    receiving.shutdown();
    for h in hosts.into_iter().flatten() {
        h.shutdown();
    }
}

#[test]
fn a_slow_learner_finishes_one_copy_across_automatic_cuts() {
    catch_up_during_cuts(true);
}

#[test]
fn a_slow_voter_finishes_one_copy_across_automatic_cuts() {
    catch_up_during_cuts(false);
}

#[test]
fn leased_images_bound_retirement_and_cleanup_resumes() {
    let root = Directory::new();
    let members = peers(3);
    let host = Host::start(
        config(&root.0, 168, 1, &members[..1], true),
        Machine::open(root.0.join("source")),
    )
    .unwrap();
    until(|| host.status().is_leader && host.status().applied.term == host.status().term);
    for peer in &members[1..] {
        let p = change(&host, MembershipChange::AddLearner(peer.clone()));
        assert_eq!(p.wait(Duration::from_secs(8)), ProposalStatus::Applied);
    }
    host.checkpoint().unwrap();
    let mut held = vec![];
    let write = || {
        let p = host.propose(host.status().term, vec![1; 512]).unwrap();
        assert_eq!(p.wait(Duration::from_secs(8)), ProposalStatus::Applied);
        p.position
    };
    for id in [2, 3] {
        let mut cfg = config(&root.0, host.status().group, id, &members, true);
        cfg.peers = members[..1].to_vec();
        let machine = Machine::open(root.0.join(format!("app-{id}")));
        let (resume, pause) = std::sync::mpsc::channel();
        *machine.pause_validation.lock() = Some(pause);
        let replica = Host::start(cfg, machine.clone()).unwrap();
        until(|| machine.pause_validation.lock().is_none());
        held.push((resume, replica));
        let position = write();
        assert_eq!(host.checkpoint().unwrap(), position);
    }
    let next = write();
    let result = host.checkpoint();
    let root = root.0.join("raft-1");
    let count = || fs::read_dir(root.join("checkpoints")).unwrap().count();
    let before = count();
    host.set_checkpoint_bytes(256).unwrap();
    let through = write();
    for (resume, _) in &held {
        resume.send(()).unwrap();
    }
    assert!(
        matches!(result, Err(raft_host::HostError::Unavailable(_))),
        "{result:?}"
    );
    assert_eq!(before, 3, "two leased plus the current generation");
    until(|| host.status().checkpoint.index >= through.index && count() == 1);
    for (_, replica) in held {
        until(|| replica.status().applied.index >= next.index);
        replica.shutdown();
    }
    host.shutdown();
}

fn restart_with_partial_checkpoint(members: Vec<Peer>) {
    let root = Directory::new();
    let app = root.0.join("app");
    let machine = Machine::open(app.clone());
    let log = Writer::open(&root.0, &members, true, machine.clone());
    let cut = log.write(b"committed");
    let published = match &log {
        Writer::Direct(h) => h.checkpoint().unwrap(),
        Writer::Raft(h) => h.checkpoint().unwrap(),
    };
    assert_eq!(published, cut);
    log.stop();
    drop(machine);

    let log_root = root
        .0
        .join(if members.is_empty() { "log" } else { "raft-1" });
    let checkpoints = log_root.join("checkpoints");
    let retained = fs::read_dir(&checkpoints)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let partial = retained.with_extension("tmp");
    fs::create_dir(&partial).unwrap();
    fs::hard_link(retained.join("state"), partial.join("000007.sst")).unwrap();
    let other = [
        "notes.tmp",
        "0-1-ab.tmp",
        "+8-1-a.tmp",
        "9-01-ab.tmp",
        "10-2-0ab.tmp",
        "11-2-aB.tmp",
        "11-2-x.tmp",
        "11-2-.tmp",
        "9-2-ab.tmp.tmp",
        "9-2-ab-cd.tmp",
        "18446744073709551616-2-a.tmp",
        "11-2-123456789abcdef0123456789abcdef01.tmp",
        "incoming-11-2.tmp",
    ];
    for name in other {
        fs::create_dir(checkpoints.join(name)).unwrap();
    }
    fs::write(checkpoints.join("17-2-aa.tmp"), b"file").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&retained, checkpoints.join("18-2-aa.tmp")).unwrap();
    let image = log_root.join("images/notes.tmp");
    fs::write(&image, b"unrelated").unwrap();

    fs::remove_dir_all(&app).unwrap();
    let machine = Machine::open(app);
    let log = Writer::open(&root.0, &members, false, machine.clone());
    assert_eq!(log.status().checkpoint, cut);
    assert_eq!(machine.bytes(), b"committed");
    assert!(retained.is_dir());
    assert!(!partial.exists(), "unfinished links left behind");
    for name in other {
        assert!(checkpoints.join(name).is_dir(), "removed {name}");
    }
    assert_eq!(fs::read(checkpoints.join("17-2-aa.tmp")).unwrap(), b"file");
    #[cfg(unix)]
    assert!(checkpoints.join("18-2-aa.tmp").is_symlink());
    assert_eq!(fs::read(image).unwrap(), b"unrelated");
    log.stop();
}

#[test]
fn local_restart_removes_only_owned_checkpoint_temporaries() {
    restart_with_partial_checkpoint(vec![]);
}

#[test]
fn raft_restart_removes_only_owned_checkpoint_temporaries() {
    restart_with_partial_checkpoint(peers(1));
}

fn failed_learner_checkpoint(remove: bool) {
    let root = Directory::new();
    let peers = peers(2);
    let machine = Machine::open(root.0.join("leader"));
    let host = Host::start(config(&root.0, 169, 1, &peers[..1], true), machine.clone()).unwrap();
    until(|| host.status().is_leader && host.status().applied.term == host.status().term);
    let p = change(&host, MembershipChange::AddLearner(peers[1].clone()));
    assert_eq!(p.wait(Duration::from_secs(8)), ProposalStatus::Applied);
    let (started, attempts) = std::sync::mpsc::channel();
    let (release, pause) = std::sync::mpsc::channel();
    *machine.seal_started.lock() = Some(started);
    *machine.pause_seal.lock() = Some(pause);
    machine.fail_seal.store(true, Ordering::SeqCst);
    let mut cfg = config(&root.0, host.status().group, 2, &peers, true);
    cfg.peers = peers[..1].to_vec();
    let learner = Host::start(cfg, Machine::open(root.0.join("learner"))).unwrap();
    // The learner has asked for an image. Disconnect before creation fails.
    attempts.recv_timeout(Duration::from_secs(15)).unwrap();
    learner.shutdown();
    let failed_after = Instant::now();
    release.send(()).unwrap();
    until(|| host.status().log.checkpoint_error.is_some());
    if remove {
        let remove = change(&host, MembershipChange::Remove(2));
        assert_eq!(remove.wait(Duration::from_secs(8)), ProposalStatus::Applied);
        assert!(host.status().membership.learners.is_empty());
        assert!(host.status().log.checkpoint_error.is_none());
        assert!(host.status().stalled.is_none());
        host.shutdown();
        return;
    }
    machine.fail_seal.store(false, Ordering::SeqCst);
    let retry = attempts.recv_timeout(Duration::from_secs(15)).unwrap();
    assert!(
        retry.duration_since(failed_after) >= Duration::from_secs(1),
        "learner retried after {:?}",
        retry.duration_since(failed_after)
    );
    until(|| host.status().checkpoint == p.position && !host.status().log.checkpointing);
    assert!(host.status().log.checkpoint_error.is_none());
    host.shutdown();
}

#[test]
fn an_offline_learners_failed_checkpoint_observes_retry_delay() {
    failed_learner_checkpoint(false);
}

#[test]
fn removing_the_last_waiting_learner_clears_its_checkpoint_error() {
    failed_learner_checkpoint(true);
}

fn cancel_checkpoint_retry(members: Vec<Peer>, while_sealing: bool) {
    let root = Directory::new();
    let machine = Machine::open(root.0.join("app"));
    let log = Writer::open(&root.0, &members, true, machine.clone());
    log.set(1024).unwrap();
    machine.fail_seal.store(true, Ordering::SeqCst);
    let (release, pause) = std::sync::mpsc::channel();
    if while_sealing {
        *machine.pause_seal.lock() = Some(pause);
    }
    log.write(&vec![1; 2048]);
    if while_sealing {
        until(|| log.status().log.checkpointing && machine.pause_seal.lock().is_none());
    } else {
        until(|| log.status().log.checkpoint_error.is_some());
    }
    log.set(1 << 20).unwrap();
    if while_sealing {
        release.send(()).unwrap();
    }
    until(|| !log.status().log.checkpointing);
    let status = log.status();
    assert!(!status.log.due());
    assert_eq!(status.checkpoint, Position::default());
    assert!(status.log.checkpoint_error.is_none(), "{status:?}");
    assert!(status.stalled.is_none());
    // Crossing the next threshold must not resurface the previous error.
    machine.fail_seal.store(false, Ordering::SeqCst);
    let (resume, pause) = std::sync::mpsc::channel();
    *machine.pause_seal.lock() = Some(pause);
    log.set(1024).unwrap();
    until(|| log.status().log.checkpointing && machine.pause_seal.lock().is_none());
    assert!(log.status().log.checkpoint_error.is_none());
    resume.send(()).unwrap();
    until(|| log.status().checkpoint == log.status().applied && !log.status().log.checkpointing);
    log.stop();
}

#[test]
fn local_raising_the_limit_clears_a_checkpoint_error() {
    for during in [false, true] {
        cancel_checkpoint_retry(vec![], during);
    }
}

#[test]
fn raft_raising_the_limit_clears_a_checkpoint_error() {
    for during in [false, true] {
        cancel_checkpoint_retry(peers(1), during);
    }
}

#[test]
fn direct_databases_wait_for_each_other_then_enroll_an_evicted_prefix() {
    // Limit only this child. Other protocol cases use the process defaults.
    const ISOLATED: &str = "MAKO_TEST_DIRECT_LOG_CACHE";
    if std::env::var_os(ISOLATED).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "retention::direct_databases_wait_for_each_other_then_enroll_an_evicted_prefix", "--nocapture"])
            .env(ISOLATED, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert!(raft_host::set_log_cache_limits(0, 1).is_err());
    assert!(raft_host::set_log_cache_limits(1024, 0).is_err());
    raft_host::set_log_cache_limits(1024, 1).unwrap();
    let root = Directory::new();
    let other = Directory::new();
    let first = Machine::open(root.0.join("app"));
    let second = Machine::open(other.0.join("app"));
    let Writer::Direct(a) = Writer::open(&root.0, &[], true, first.clone()) else { unreachable!() };
    let Writer::Direct(b) = Writer::open(&other.0, &[], true, second.clone()) else { unreachable!() };
    let beginning = a.status().applied;
    assert_eq!(beginning.index, 1);
    first.block_apply.store(true, Ordering::SeqCst);
    let writer = a.clone();
    let blocked = std::thread::spawn(move || writer.propose(beginning.term, b"first".to_vec()).unwrap());
    until(|| a.status().committed.index == beginning.index + 1);
    assert_eq!(a.status().applied, beginning);
    let waiting = b.clone();
    let prior = b.status().committed;
    let next = std::thread::spawn(move || waiting.propose(prior.term, vec![3; 4096]).unwrap());
    until(|| b.status().stalled.as_deref().is_some_and(|s| s.contains("waiting for durable application")));
    assert_eq!(b.status().committed, prior);
    first.block_apply.store(false, Ordering::SeqCst);
    let saved = blocked.join().unwrap();
    assert_eq!(saved.wait(Duration::from_secs(8)), ProposalStatus::Applied);
    assert_eq!(next.join().unwrap().wait(Duration::from_secs(8)), ProposalStatus::Applied);
    assert_eq!(second.bytes(), vec![3; 4096]);
    assert!(b.status().stalled.is_none());
    // The second database's oversized entry evicted the only cached point.
    let anchor = raft_host::OrderedEntry::local(None).fingerprint(beginning, [0; 32]);
    let digest = raft_host::OrderedEntry::local(Some(b"first")).fingerprint(saved.position, anchor);
    let tail = vec![7; 96 * 1024];
    let end = a.propose(beginning.term, tail.clone()).unwrap();
    assert_eq!(end.wait(Duration::from_secs(8)), ProposalStatus::Applied);
    assert!(a.enroll(saved.position, [0; 32], [1; 32]).is_err());
    let wrong_term = Position { index: saved.position.index, term: saved.position.term + 1 };
    assert!(a.enroll(wrong_term, digest, [2; 32]).is_err());
    a.enroll(saved.position, digest, [3; 32]).unwrap();
    a.shutdown();
    b.shutdown();
    drop((a, b, first, second));
    // Neither the lost working generation nor the old cache can seed replay.
    fs::remove_dir_all(root.0.join("app")).unwrap();
    let restored = Machine::open(root.0.join("app"));
    let Writer::Direct(a) = Writer::open(&root.0, &[], false, restored.clone()) else { unreachable!() };
    assert_eq!(a.status().applied, end.position);
    assert_eq!(restored.bytes(), [b"first".as_slice(), &tail].concat());
    a.enroll(saved.position, digest, [4; 32]).unwrap();
    a.shutdown();
}
