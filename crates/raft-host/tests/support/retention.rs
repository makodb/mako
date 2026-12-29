use super::*;
use raft_host::{LocalConfig, LocalHost, Proposal, Status};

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
        assert_eq!(log.status().log.checkpoint_bytes, 256 << 20);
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
    let current = leader(&hosts);
    let host = hosts[current].as_ref().unwrap();
    let lag = (current + 1) % 3;
    let voter = hosts[lag].as_ref().unwrap();
    let id = lag as u16 + 1;
    machines[lag].fail_seal.store(true, Ordering::SeqCst);
    let write = |bytes| {
        let p = host.propose(host.status().term, bytes).unwrap();
        applied(&p, &hosts);
        p.position
    };
    let first = write(vec![7; (1 << 20) + 65536]);
    until(|| hosts.iter().flatten().all(|h| h.status().applied == first));
    // All three have exactly the same prefix when the new limit commits.
    host.set_checkpoint_bytes(4096).unwrap();
    until(|| host.status().checkpoint.index > first.index && voter.status().log.checkpoint_error.is_some());
    let blocked = voter.status();
    assert!(blocked.log.full() && blocked.stalled.as_ref().unwrap().contains("log limit"));
    let suffix = write(b"small".to_vec());
    until(|| host.status().peer_errors.get(&id).is_some_and(|s| s.contains("log limit")));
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
