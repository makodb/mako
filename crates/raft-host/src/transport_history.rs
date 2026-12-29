//! Drive a real follower with a deterministic peer. In particular, a
//! SnapshotFinish can race with ordinary Append catching up to its cut.
use super::*;
use crate::{
    offline::tests::Machine,
    wire::{Batch, Command, Request},
    Host, Isolation, OrderedEntry,
};
use std::{net::TcpListener, time::{Duration, Instant}};

#[test]
fn follower_refuses_a_different_prefix_before_append_or_snapshot_credit() {
    let root = std::env::temp_dir().join(format!("raft-follower-prefix-{}", std::process::id()));
    let address = || TcpListener::bind("127.0.0.1:0").unwrap();
    let sender = address();
    let listen = address().local_addr().unwrap().to_string();
    let cfg = Config {
        node: 2,
        group: 533,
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
    let cut = Position { index: 2, term: 1 };
    let prefix = |first: &[u8]| {
        let prior = OrderedEntry::local(Some(first))
            .fingerprint(Position { index: 1, term: 1 }, [0; 32]);
        OrderedEntry::local(Some(b"same")).fingerprint(cut, prior)
    };
    let good = prefix(b"one");
    let bad = prefix(b"two");
    let begin = |digest| Request::SnapshotBegin {
        term: 1, position: cut, digest: [1; 32], fingerprint: Some(digest),
    };
    let rejected = |reply| {
        assert!(matches!(&reply, Response::Error(e) if e.contains("cumulative")), "{reply:?}");
    };
    // No overlap yet. The files are private and cannot certify a prefix.
    assert!(matches!(request(begin(bad)), Response::Snapshot { accepted: true, .. }));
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
    rejected(request(Request::SnapshotFinish { term: 1, position: cut }));
    let append = |digest| Request::Append {
        term: 1, previous: cut, fingerprint: Some(digest), commit: 3,
        batch: Batch(vec![(1, Command::Data(Arc::from(*b"next")))]),
    };
    for compacted in [false, true] {
        if compacted {
            assert_eq!(follower.checkpoint().unwrap(), cut);
        }
        rejected(request(append(bad)));
        rejected(request(begin(bad)));
        assert_eq!(follower.status().applied, cut);
        assert!(matches!(request(begin(good)), Response::SnapshotCurrent { term: 1 }));
    }
    assert!(matches!(request(append(good)), Response::Append { accepted: true, last: 3, .. }));
    drop(client);
    poll.shutdown();
    follower.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn late_covered_replies_preserve_terms_and_only_report_comparable_mismatches() {
    let root = std::env::temp_dir().join(format!("raft-late-covered-{}", std::process::id()));
    let listen = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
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
    let complete = |peer, tag, cut, term| {
        host.shared
            .tx
            .send(Message::Network(
                generation,
                peer,
                tag,
                Ok(Response::Covered {
                    term,
                    cut,
                    fingerprint: [7; 32],
                }),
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
        first,
        term,
    );
    complete(
        3,
        Tag::LearnerAppend {
            peer: 3,
            term,
            end: cut.index,
        },
        cut,
        term,
    );
    complete(
        4,
        Tag::Append {
            slot: usize::MAX,
            term,
            round: 1,
            end: first.index,
        },
        first,
        term + 4,
    );
    while host.status().term < term + 4 {
        assert!(Instant::now() < until, "ignored a higher term");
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
}
