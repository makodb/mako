//! Drive a real follower with a deterministic peer. In particular, a
//! SnapshotFinish can race with ordinary Append catching up to its cut.
use super::*;
use crate::{
    offline::tests::Machine,
    wire::{Batch, Command, Request},
    Host, Isolation, OrderedEntry,
};
use std::time::{Duration, Instant};

#[test]
fn a_damaged_snapshot_never_starts_a_transfer() {
    use crate::{Membership, StateMachine};
    use srpc::request_queue::ByteBudget;
    use std::fs;

    let root = std::env::temp_dir().join(format!("raft-send-check-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let machine = Machine::default();
    let at = Position { index: 1, term: 1 };
    machine.apply(at, Some(b"rows")).unwrap();
    let membership = Membership::bootstrap(vec![Peer {
        id: 1, address: "127.0.0.1:1".into(), endpoint: String::new(),
    }]).unwrap();
    let image = snapshot::freeze(&root, 55, at, &machine, &membership, [0; 32], Default::default())
        .unwrap().finish(&machine, None).unwrap();
    image.verify_recovery().unwrap();
    let file = image.directory.join("state");
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(file, bytes).unwrap();
    let poll = PollThread::create();
    let client = Client::create(poll.clone());
    let mut counter = 0;
    let result = send_snapshot(
        &client, &Config::default(), 2,
        SnapshotOffer { image, term: 1, fingerprint: Some([0; 32]) },
        &Isolation::default(), (0, &mut counter), ByteBudget::new(1).reserve(1).unwrap(),
    );
    drop(client);
    poll.shutdown();
    assert_eq!(result.err().as_deref(), Some("checkpoint file state corrupt"));
    assert_eq!(counter, 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn disconnected_peer_does_not_queue_raft_requests_for_replay() {
    let poll = PollThread::create();
    let client = Client::create(poll.clone());
    // Exercise both the initial connection and a replacement on the same client.
    for _ in 0..2 {
        let listener = mako_test_ports::listener();
        let address = CString::new(listener.local_addr().unwrap().to_string()).unwrap();
        assert_eq!(connect_peer(&client, &address), 0);
        let (stream, _) = listener.accept().unwrap();
        drop(listener);
        drop(stream);
        let end = Instant::now() + Duration::from_secs(5);
        while client.connected() {
            assert!(Instant::now() < end, "peer close was not observed");
            std::thread::sleep(Duration::from_millis(5));
        }
        // A disconnect can race the worker between checking the connection
        // and submitting its request. There must be no queued future to wait on.
        let result = client.request(wire::RPC, &FutureAttr::default(), |_| {});
        assert_eq!(result.err(), Some(srpc::client::CLIENT_ERR_NOT_CONNECTED));
        client.close();
    }
    drop(client);
    poll.shutdown();
}

fn with_follower(group: u64, check: impl FnOnce(&Host, &dyn Fn(Request) -> Response)) {
    let root = std::env::temp_dir().join(format!("raft-follower-prefix-{group}-{}", std::process::id()));
    let sender = mako_test_ports::listener();
    let listen = mako_test_ports::address();
    let cfg = Config {
        node: 2,
        group,
        listen: listen.clone(),
        peers: vec![
            Peer { id: 1, address: sender.local_addr().unwrap().to_string(), endpoint: String::new() },
            Peer { id: 2, address: listen.clone(), endpoint: String::new() },
        ],
        directory: root.clone(),
        create: true,
        ..Config::default()
    };
    let follower = Host::start(cfg.clone(), Arc::new(Machine::default())).unwrap();
    let cfg = Config { node: 1, ..cfg };
    let poll = PollThread::create();
    let client = Client::create(poll.clone());
    let address = CString::new(listen).unwrap();
    assert_eq!(client.connect(address.as_ptr(), true), 0);
    let request = |rpc| call(&client, &cfg, 2, rpc, &Isolation::default(), 0).unwrap();
    check(&follower, &request);
    drop(client);
    poll.shutdown();
    follower.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn follower_refuses_a_different_prefix_before_append_or_snapshot_credit() {
    with_follower(533, check_fingerprints);
}

fn check_fingerprints(follower: &Host, request: &dyn Fn(Request) -> Response) {
    let cut = Position { index: 2, term: 1 };
    let prefix = |first: &[u8]| {
        let prior = OrderedEntry::local(Some(first))
            .fingerprint(Position { index: 1, term: 1 }, [0; 32]);
        OrderedEntry::local(Some(b"same")).fingerprint(cut, prior)
    };
    let good = prefix(b"one");
    let bad = prefix(b"two");
    let begin = |transfer, digest| Request::SnapshotBegin {
        transfer,
        term: 1, position: cut, digest: [1; 32], fingerprint: Some(digest),
    };
    let rejected = |reply| {
        assert!(matches!(&reply, Response::Error(e) if e.contains("cumulative")), "{reply:?}");
    };
    // No overlap yet. The files are private and cannot certify a prefix.
    assert!(matches!(request(begin(1, bad)), Response::Snapshot { accepted: true, .. }));
    let response = request(Request::Append {
        term: 1, previous: Position::default(), fingerprint: Some([0; 32]), commit: 2,
        batch: Batch(vec![
            (1, Command::Data(Arc::from(*b"one"))),
            (1, Command::Data(Arc::from(*b"same"))),
        ]),
    });
    assert!(matches!(response, Response::Append { accepted: true, .. }), "{response:?}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while follower.status().applied != cut {
        assert!(Instant::now() < deadline, "{:?}", follower.status());
        std::thread::sleep(Duration::from_millis(5));
    }
    rejected(request(Request::SnapshotFinish { term: 1, transfer: 1, position: cut }));
    let append = |digest| Request::Append {
        term: 1, previous: cut, fingerprint: Some(digest), commit: 3,
        batch: Batch(vec![(1, Command::Data(Arc::from(*b"next")))]),
    };
    for (n, compacted) in [false, true].into_iter().enumerate() {
        let attempt = 2 + 2 * n as u64;
        if compacted {
            assert_eq!(follower.checkpoint().unwrap(), cut);
        }
        rejected(request(append(bad)));
        rejected(request(begin(attempt, bad)));
        assert_eq!(follower.status().applied, cut);
        assert!(matches!(request(begin(attempt + 1, good)), Response::SnapshotCurrent { term: 1 }));
    }
    // A cut in the middle of the RPC is an authenticated probe hint.
    // Do not save the suffix or give credit for it until the next Append.
    let across = |first: &'static [u8]| Request::Append {
        term: 1, previous: Position::default(), fingerprint: Some([0; 32]), commit: 3,
        batch: Batch(vec![
            (1, Command::Data(Arc::from(first))),
            (1, Command::Data(Arc::from(*b"same"))),
            (1, Command::Data(Arc::from(*b"next"))),
        ]),
    };
    rejected(request(across(b"two")));
    let probe = request(across(b"one"));
    assert!(matches!(probe, Response::Append {
        accepted: false, last: 2, compacted: Some((at, prefix)), ..
    } if at == cut && prefix == good), "{probe:?}");
    assert_eq!(follower.status().committed, cut);
    let covered = request(Request::Append {
        term: 1, previous: Position::default(), fingerprint: Some([0; 32]),
        commit: 1, batch: Batch(vec![(1, Command::Data(Arc::from(*b"one")))]),
    });
    assert!(matches!(covered, Response::Covered {
        cut: at, fingerprint, term: 1,
    } if at == cut && fingerprint == good), "{covered:?}");
    assert!(matches!(request(append(good)), Response::Append { accepted: true, last: 3, .. }));
}

#[test]
fn full_follower_saves_through_the_election_noop_without_confirming_the_whole_batch() {
    with_follower(535, |follower, request| {
        let mut entries = vec![
            (1, Command::CheckpointBytes(1)),
            (1, Command::Data(vec![5; 2 << 20].into())),
        ];
        let append = |term, commit, batch| Request::Append {
            term, previous: Position::default(), fingerprint: Some([0; 32]), commit, batch: Batch(batch),
        };
        // An uncommitted shrink counts against admission, even before the
        // setting can be applied. There is no committed cut to reclaim yet.
        let saved = request(append(1, 0, entries.clone()));
        assert!(matches!(saved, Response::Append { accepted: true, last: 2, .. }), "{saved:?}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !follower.status().log.full() {
            assert!(Instant::now() < deadline, "{:?}", follower.status());
            std::thread::sleep(Duration::from_millis(5));
        }
        let repeated = request(append(1, 0, entries.clone()));
        assert!(matches!(repeated, Response::Append { accepted: true, last: 2, .. }), "{repeated:?}");
        entries.extend([
            (1, Command::Data(Arc::from(*b"inherited"))),
            (2, Command::Noop),
            (2, Command::Data(Arc::from(*b"retry"))),
        ]);
        let reply = request(append(2, 5, entries.clone()));
        assert!(matches!(&reply, Response::Pressure { term: 2, reason } if reason.contains("log limit")), "{reply:?}");
        let mut digest = [0; 32];
        let mut receipts = Vec::new();
        for (index, (term, cmd)) in entries.iter().enumerate() {
            let at = Position { index: index as u64 + 1, term: *term };
            digest = cmd.ordered(&mut Vec::new()).unwrap().fingerprint(at, digest);
            receipts.push((at, digest));
        }
        let retry = |n: usize| Request::Append {
            term: 2, previous: receipts[n - 1].0, fingerprint: Some(receipts[n - 1].1),
            commit: 5, batch: Batch(entries[n..].to_vec()),
        };
        let probe = request(retry(5));
        assert!(matches!(probe, Response::Append { accepted: false, last: 4, .. }), "{probe:?}");
        while follower.status().checkpoint.index != 4 {
            let s = follower.status();
            assert!(s.committed.index <= 4 && s.failure.is_none() && Instant::now() < deadline, "{s:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(follower.status().committed, receipts[3].0);
        let saved = request(retry(4));
        assert!(matches!(saved, Response::Append { accepted: true, last: 5, .. }), "{saved:?}");
    });
}

#[test]
fn late_covered_replies_preserve_terms_and_only_report_comparable_mismatches() {
    let root = std::env::temp_dir().join(format!("raft-late-covered-{}", std::process::id()));
    let listen = mako_test_ports::address();
    let host = Host::start(
        Config {
            node: 1,
            group: 534,
            listen: listen.clone(),
            peers: vec![Peer {
                id: 1,
                address: listen,
                endpoint: String::new(),
            }],
            directory: root.clone(),
            create: true,
            election_timeout: Duration::from_millis(350),
            ..Config::default()
        },
        Arc::new(Machine::default()),
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(15);
    while !host.status().is_leader || host.status().applied.index == 0 {
        assert!(Instant::now() < until, "{:?}", host.status());
        std::thread::sleep(Duration::from_millis(5));
    }
    let first = host.status().applied;
    let term = first.term;
    host.set_checkpoint_bytes(1 << 20).unwrap();
    let cut = host.checkpoint().unwrap();
    assert!(cut.index > first.index);
    let generation = host.status().membership.index;
    // Inject completions into the actual event loop after the leader has
    // compacted. No live peer can overwrite these diagnostics on the next tick.
    let covered = |cut, term| Response::Covered {
        term,
        cut,
        fingerprint: [7; 32],
    };
    let complete = |peer, tag, reply| {
        host.shared
            .tx
            .send(Message::Network(
                generation,
                peer,
                tag,
                Ok(reply),
                Instant::now(),
            ))
            .unwrap();
    };
    complete(
        2,
        Tag::LearnerSnapshot {
            peer: 2,
            position: first,
            term,
        },
        covered(first, term),
    );
    complete(
        3,
        Tag::LearnerAppend {
            peer: 3,
            term,
            end: cut.index,
        },
        covered(cut, term),
    );
    complete(
        6,
        Tag::Retired,
        Response::Append {
            accepted: true,
            term,
            last: cut.index + 1,
            compacted: Some((cut, [7; 32])),
            installed: true,
        },
    );
    complete(
        4,
        Tag::Append {
            slot: usize::MAX,
            term,
            round: 1,
            end: first.index,
        },
        covered(first, term + 4),
    );
    while host.status().term < term + 4 {
        assert!(Instant::now() < until, "ignored a higher term");
        std::thread::sleep(Duration::from_millis(5));
    }
    // An expired slot can report pressure in a later term. It has no
    // replication credit but must still fence the former leader.
    complete(
        5,
        Tag::Append {
            slot: usize::MAX,
            term,
            round: 1,
            end: cut.index,
        },
        Response::Pressure {
            term: term + 8,
            reason: "log limit".into(),
        },
    );
    while host.status().term < term + 8 {
        assert!(Instant::now() < until, "ignored a higher term on pressure");
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = host.status();
    host.shutdown();
    std::fs::remove_dir_all(root).unwrap();
    assert!(status.failure.is_none());
    assert!(status
        .peer_errors
        .get(&3)
        .unwrap()
        .contains("fingerprint mismatch"));
    assert!(!status.peer_errors.contains_key(&2), "{status:?}");
    assert!(!status.peer_errors.contains_key(&4), "{status:?}");
    assert_eq!(status.peer_errors[&5], "log limit");
    assert!(status.peer_errors[&6].contains("hint cannot accept"));
}
