use super::*;
#[path = "session_vote.rs"]
mod vote;
use mako_runtime::{
    client::resolve_transaction, gateway, gateway_client::GatewayClient, receiver::RunningShard,
};
use sto_core::protocol::{
    contracts::CommitLog,
    journal::{self, Journal, Member, Outcome, Record, Transaction, TransactionId},
    sessions::{Kind as SessionKind, Limits, SessionKey},
};

pub(super) fn descriptor(session: SessionKey, n: u64) -> Transaction {
    Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: session.id,
            attempt: n,
            token: session.token,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(10_000 + n, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["local".into()],
            lease: 7,
        }],
    }
}

pub(super) fn metadata(store: &Store, kind: u8) -> usize {
    store
        .database
        .persistent()
        .unwrap()
        .metadata()
        .unwrap()
        .iter()
        .filter(|(key, _)| key[0] == kind)
        .count()
}

#[test]
fn open_registration_prepare_decision_ack_and_expiry_survive_each_restart() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let limits = Limits {
        max_sessions: 2,
        window: 3,
        ..Limits::default()
    };
    sessions.configure(limits).unwrap();
    stop(log, store);
    let (log, store) = start(root.path(), false);
    assert_eq!(log.sessions().unwrap().limits().unwrap(), limits);
    // Simulate losing the first open reply. A retry must consume a fresh ID.
    let lost = log.sessions().unwrap().open(SessionKind::Client).unwrap();
    stop(log, store);
    let (log, store) = start(root.path(), false);
    let session = log.sessions().unwrap().open(SessionKind::Client).unwrap();
    assert!(session.id > lost.id);
    assert_ne!(session.token, lost.token);
    assert_eq!(
        log.sessions()
            .unwrap()
            .open(SessionKind::Client)
            .unwrap_err()
            .code,
        ErrorCode::SessionBusy
    );
    let tx = descriptor(session, 2);
    let network = Arc::new(Network::default());
    assert_eq!(
        resolve_transaction(network, store.clone(), tx.id, Duration::from_secs(5))
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    // The delayed first request is still legal after that honest answer.
    let records = [
        Record::Begin(tx.clone()),
        Record::Prepare {
            transaction: tx.clone(),
            rows: Vec::new(),
            receipt: None,
        },
        Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
        Record::Complete {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
    ];
    stop(log, store);
    for (i, record) in records.iter().enumerate() {
        let (log, store) = start(root.path(), false);
        let saved = vote::apply(&store, record);
        if i == 1 {
            log.checkpoint().unwrap();
        }
        stop(log, store);
        let (log, store) = start(root.path(), false);
        assert_eq!(log.lookup(tx.id).unwrap().as_ref(), Some(&saved));
        assert_eq!(log.apply(record).unwrap(), saved);
        // Expiry cannot remove a registered, prepared or decided but
        // incomplete transaction. This also removes the abandoned open.
        if i < 3 {
            let sessions = log.sessions().unwrap();
            sessions
                .configure(Limits {
                    idle_ms: 1,
                    ..limits
                })
                .unwrap();
            std::thread::sleep(Duration::from_millis(5));
            sessions.expire_idle().unwrap();
            assert_eq!(log.lookup(tx.id).unwrap().as_ref(), Some(&saved));
            assert_eq!(
                log.lookup(descriptor(lost, 1).id).unwrap_err().code,
                ErrorCode::SessionExpired
            );
            sessions.configure(limits).unwrap();
        }
        stop(log, store);
    }
    let (log, store) = start(root.path(), false);
    let sessions = log.sessions().unwrap();
    let third = descriptor(session, 3);
    // Number 1 was allocated and sealed without a registration.
    let permit = log.admit().unwrap();
    let reservation = sessions
        .reserve(
            third.id,
            2,
            SessionKind::Client,
            permit.authority().unwrap(),
        )
        .unwrap();
    log.apply(&Record::Begin(third.clone())).unwrap();
    drop(reservation);
    drop(permit);
    for id in [tx.id, descriptor(session, 1).id] {
        assert_eq!(log.lookup(id).unwrap_err().code, ErrorCode::OldNumber);
    }
    assert_eq!(metadata(&store, 2), 1);
    log.checkpoint().unwrap();
    stop(log, store);

    let (log, store) = start(root.path(), false);
    for record in &records {
        assert_eq!(log.apply(record).unwrap_err().code, ErrorCode::OldNumber);
    }
    let network = Arc::new(Network::default());
    // Normal recovery can abort the registration that never prepared.
    assert_eq!(
        resolve_transaction(network, store.clone(), third.id, Duration::from_secs(5)).unwrap(),
        Outcome::Abort
    );
    let sessions = log.sessions().unwrap();
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    assert_eq!(metadata(&store, 2), 0);
    assert_eq!(metadata(&store, 4), 0);
    stop(log, store);

    let (log, store) = start(root.path(), false);
    assert_eq!(
        log.lookup(tx.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    for record in &records {
        assert_eq!(
            log.apply(record).unwrap_err().code,
            ErrorCode::SessionExpired
        );
    }
    log.sessions().unwrap().configure(limits).unwrap();
    assert!(
        log.sessions()
            .unwrap()
            .open(SessionKind::Client)
            .unwrap()
            .id
            > session.id
    );
    stop(log, store);
}

pub(super) fn gateway(store: &Arc<Store>) -> RunningShard {
    gateway_with_workers(store, 2)
}

pub(super) fn gateway_with_workers(store: &Arc<Store>, workers: usize) -> RunningShard {
    RunningShard::start_with_gateway(
        store.clone(),
        Arc::new(Network::default()),
        &mako_test_ports::address(),
        1,
        1,
        16,
        gateway::Config {
            schema: Schema::new(
                vec![TableSpec {
                    id: 1,
                    name: "rows".into(),
                    kind: Kind::Governed,
                    warehouse: false,
                    initial_owner: 0,
                }],
                1,
                0,
            )
            .unwrap(),
            endpoints: BTreeMap::new(),
            replicas: BTreeMap::new(),
            workers,
        },
    )
    .unwrap()
}

pub(super) fn resume(server: &RunningShard, id: SessionKey, n: u64) -> GatewayClient {
    GatewayClient::with_identity(
        Arc::new(Network::default()),
        server.address().to_owned(),
        id,
        n,
        Duration::from_secs(5),
    )
    .unwrap()
}

#[test]
fn overlapping_gateway_retries_join_the_original_operation() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    for n in 1..=8 {
        let left = resume(&server, session, n);
        let right = resume(&server, session, n);
        let ready = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            for mut caller in [left, right] {
                let ready = ready.clone();
                scope.spawn(move || {
                    ready.wait();
                    assert!(caller.insert(target(), &n.to_be_bytes(), b"once").unwrap());
                });
            }
        });
        assert_eq!(metadata(&store, 2), 1);
        assert_eq!(metadata(&store, 3), 1);
    }
    drop(server);
    stop(log, store);
}

#[test]
fn gateway_retains_out_of_order_results_until_the_client_reports_delivery() {
    use mako_sharding::gateway as core;
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    let request = |n: u64, kind| GatewayRequest {
        client: session.id,
        sequence: n,
        session: 0,
        kind,
        target: Some(target()),
        key: n.to_be_bytes().to_vec(),
        value: b"first".to_vec(),
        forwarded: false,
    };
    let call = |address: &str, message| {
        Network::default()
            .call(address, message, Duration::from_secs(5))
            .unwrap()
    };
    let numbered = |n, kind, acknowledged| Message::NumberedGateway {
        request: request(n, kind),
        token: session.token,
        acknowledged,
    };
    // The first request, or its delayed copy, acknowledges nothing.
    let first = |n| numbered(n, core::INSERT, 0);
    // The ID alone does not reach the session.
    assert!(
        matches!(call(server.address(), Message::Gateway(request(1, core::INSERT))),
        Reply::Error(e) if e.code == ErrorCode::SessionExpired)
    );
    for n in [2, 1] {
        let reply = call(server.address(), first(n));
        assert!(
            matches!(&reply, Reply::Gateway(result)
            if result.outcome == core::COMMITTED && result.op_result),
            "{reply:?}"
        );
    }
    assert_eq!(metadata(&store, 2), 2);
    assert_eq!(metadata(&store, 3), 2);
    // Both closing requests are rejected because there is no group. Each
    // rejection occupies its own number, alongside the storage results.
    for n in [4, 3] {
        assert!(
            matches!(call(server.address(), numbered(n, core::COMMIT, 0)),
            Reply::Gateway(result) if result.outcome == core::REJECTED)
        );
    }
    assert_eq!(metadata(&store, 5), 2);
    assert!(
        matches!(call(server.address(), numbered(129, core::INSERT, 0)),
        Reply::Error(e) if e.code == ErrorCode::SessionBusy)
    );
    std::thread::scope(|scope| {
        for n in [6, 5] {
            let address = server.address();
            scope.spawn(move || {
                assert!(matches!(call(address, numbered(n, core::INSERT, 0)),
                    Reply::Gateway(result) if result.outcome == core::COMMITTED && result.op_result));
            });
        }
    });
    assert_eq!(metadata(&store, 2), 4);
    assert_eq!(metadata(&store, 3), 4);
    log.checkpoint().unwrap();
    drop(server);
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    // A new acknowledgement on the same INSERT recovers the original true
    // result and removes only number 1. Re-execution would return false.
    assert!(
        matches!(call(server.address(), numbered(2, core::INSERT, 1)),
        Reply::Gateway(result) if result.outcome == core::COMMITTED && result.op_result)
    );
    assert!(matches!(call(server.address(), first(1)),
        Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert_eq!(metadata(&store, 2), 3);
    assert_eq!(metadata(&store, 3), 3);
    assert_eq!(metadata(&store, 5), 2);
    assert!(
        matches!(call(server.address(), numbered(4, core::COMMIT, 3)),
        Reply::Gateway(result) if result.outcome == core::REJECTED)
    );
    assert_eq!(metadata(&store, 2), 2);
    assert_eq!(metadata(&store, 3), 2);
    assert_eq!(metadata(&store, 5), 1);
    // Different intent at the same control number cannot become a write.
    assert!(matches!(call(server.address(), first(4)),
        Reply::Gateway(result) if result.outcome == core::REJECTED));
    assert!(matches!(call(server.address(), first(6)),
        Reply::Gateway(result) if result.outcome == core::COMMITTED && result.op_result));
    assert!(matches!(call(server.address(), first(3)),
        Reply::Error(e) if e.code == ErrorCode::OldNumber));
    let sessions = log.sessions().unwrap();
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..Limits::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(10));
    sessions.expire_idle().unwrap();
    for kind in 2..=5 {
        assert_eq!(metadata(&store, kind), 0);
    }
    assert!(matches!(call(server.address(), first(4)),
        Reply::Error(e) if e.code == ErrorCode::SessionExpired));
    drop(server);
    stop(log, store);
}

#[test]
fn concurrent_gateway_group_changes_preserve_each_unacknowledged_reply() {
    use mako_sharding::gateway as core;
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let session = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    let address = server.address();
    let invoke = |sequence, kind, group| {
        let op = Message::NumberedGateway {
            token: session.token,
            request: GatewayRequest {
                client: session.id,
                sequence,
                session: group,
                kind,
                target: None,
                key: Vec::new(),
                value: Vec::new(),
                forwarded: false,
            },
            acknowledged: 0,
        };
        match Network::default()
            .call(address, op, Duration::from_secs(5))
            .unwrap()
        {
            Reply::Gateway(response) => response,
            other => panic!("unexpected reply {other:?}"),
        }
    };
    let ready = std::sync::Barrier::new(2);
    let replies = std::thread::scope(|scope| {
        let one = scope.spawn(|| {
            ready.wait();
            invoke(1, core::BEGIN, 1)
        });
        ready.wait();
        let two = invoke(2, core::BEGIN, 2);
        [one.join().unwrap(), two]
    });
    let group = match replies.clone().map(|r| r.outcome) {
        [core::COMMITTED, core::REJECTED] => 1,
        [core::REJECTED, core::COMMITTED] => 2,
        other => panic!("two incompatible group changes {other:?}"),
    };
    for reply in replies {
        assert_eq!(invoke(reply.sequence, core::BEGIN, reply.sequence), reply);
    }
    assert_eq!(invoke(3, core::ROLLBACK, group).outcome, core::COMMITTED);
    assert_eq!(invoke(4, core::BEGIN, 4).outcome, core::COMMITTED);
    assert_eq!(metadata(&store, 5), 4);
    log.checkpoint().unwrap();
    drop(server);
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    // Replaying the old close must not close the newer group.
    resume(&server, session, 3).end_session(true).unwrap();
    assert_eq!(metadata(&store, 5), 2);
    resume(&server, session, 5).end_session(false).unwrap();
    assert_eq!(metadata(&store, 5), 1);
    drop(server);
    stop(log, store);
}

#[test]
fn timer_expires_an_abandoned_session_without_client_traffic() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let id = sessions.open(SessionKind::Client).unwrap();
    let tx = descriptor(id, 1);
    log.apply(&Record::Begin(tx.clone())).unwrap();
    log.apply(&Record::Decide {
        transaction: tx.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    log.apply(&Record::Complete {
        transaction: tx.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    assert_eq!(metadata(&store, 2), 1);
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..Limits::default()
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while metadata(&store, 4) != 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "idle session was not reclaimed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(metadata(&store, 2), 0);
    assert_eq!(
        log.lookup(tx.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    stop(log, store);
}

#[test]
fn gateway_receipts_are_recovered_and_removed_with_their_result() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let mut client =
        GatewayClient::connect(server.address().to_owned(), Duration::from_secs(5)).unwrap();
    let session = client.session_id().unwrap();
    let limits = Limits {
        window: 1,
        ..Limits::default()
    };
    assert_eq!(client.set_session_limits(limits).unwrap(), limits);
    assert!(client.insert(target(), b"item", b"original").unwrap());
    assert_eq!(metadata(&store, 2), 1);
    assert_eq!(metadata(&store, 3), 1);
    log.checkpoint().unwrap();
    drop((client, server));
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    let mut resumed = resume(&server, session, 1);
    assert_eq!(resumed.session_limits().unwrap(), limits);
    // No reply reached the original caller. A second insert would return false.
    assert!(resumed.insert(target(), b"item", b"original").unwrap());
    assert_eq!(
        resume(&server, session, 1)
            .insert(target(), b"item", b"changed")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        resumed.get(target(), b"item").unwrap().as_deref(),
        Some(b"original".as_slice())
    );
    assert_eq!(metadata(&store, 2), 1);
    assert_eq!(metadata(&store, 3), 1);
    assert_eq!(
        resume(&server, session, 1)
            .insert(target(), b"item", b"original")
            .unwrap_err()
            .code,
        ErrorCode::OldNumber
    );
    resumed.begin_session().unwrap();
    assert_eq!(metadata(&store, 2), 0);
    assert_eq!(metadata(&store, 3), 0);
    resumed.put(target(), b"item", b"new").unwrap();
    resumed.end_session(true).unwrap();
    assert_eq!(metadata(&store, 2), 0);
    assert_eq!(metadata(&store, 3), 0);
    let saved = store.database.persistent().unwrap().metadata().unwrap();
    assert_eq!(
        resumed.get(target(), b"item").unwrap().as_deref(),
        Some(b"new".as_slice())
    );
    assert_eq!(metadata(&store, 3), 0);
    assert_eq!(
        store.database.persistent().unwrap().metadata().unwrap(),
        saved
    );
    resumed
        .set_session_limits(Limits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    log.sessions().unwrap().expire_idle().unwrap();
    assert_eq!(metadata(&store, 2), 0);
    assert_eq!(metadata(&store, 3), 0);
    assert_eq!(metadata(&store, 4), 0);
    assert_eq!(
        resume(&server, session, 6)
            .get(target(), b"item")
            .unwrap_err()
            .code,
        ErrorCode::SessionExpired
    );
    drop((resumed, server));
    stop(log, store);
}

#[test]
fn reconnect_restores_the_group_for_a_pending_request_and_its_closing_reply() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let mut client =
        GatewayClient::connect(server.address().to_owned(), Duration::from_secs(5)).unwrap();
    let session = client.session_id().unwrap();
    client.begin_session().unwrap();
    assert!(client.insert(target(), b"group", b"first").unwrap());
    log.checkpoint().unwrap();
    drop((client, server));
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    let mut client = resume(&server, session, 2);
    // A second execution of INSERT would return false.
    assert!(client.insert(target(), b"group", b"first").unwrap());
    assert_eq!(metadata(&store, 3), 1);
    client.end_session(false).unwrap();
    assert_eq!(metadata(&store, 3), 0);
    let mut retry = resume(&server, session, 3);
    retry.end_session(false).unwrap();
    assert_eq!(
        retry.get(target(), b"group").unwrap(),
        Some(b"first".to_vec())
    );
    assert_eq!(metadata(&store, 4), 1);
    drop((client, retry, server));
    stop(log, store);
}

#[test]
fn delayed_execution_and_completion_packets_cannot_bypass_retirement_on_a_bound_stream() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let sid = sessions.open(SessionKind::Client).unwrap();
    let original = descriptor(sid, 1);
    let server = gateway(&store);
    let transport = Network::default();
    let send = |message| {
        transport
            .call(server.address(), message, Duration::from_secs(5))
            .unwrap()
    };
    // Bind the lane as the first run does, while its body is admitted.
    let claim = Message::OpenNumberedStream {
        id: original.id,
        run: 1,
    };
    let lease = {
        let permit = log.admit().unwrap();
        let _pin = sessions
            .reserve(
                original.id,
                0,
                SessionKind::Client,
                permit.authority().unwrap(),
            )
            .unwrap();
        match send(claim.clone()) {
            Reply::OpenStream(Ok(lease)) => lease,
            reply => panic!("missing stream lease: {reply:?}"),
        }
    };
    let finish = |tx: &Transaction| {
        log.apply(&Record::Begin(tx.clone())).unwrap();
        vote::apply(
            &store,
            &Record::Prepare {
                transaction: tx.clone(),
                rows: vec![],
                receipt: None,
            },
        );
        log.apply(&Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
        log.apply(&Record::Complete {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
    };
    finish(&original);
    let stream = Stream { node: 0, worker: 0 };
    let delayed = Message::Participant(Request {
        stream,
        identity: Identity {
            incarnation: lease,
            attempt: 1,
            sequence: 1,
            term: 0,
        },
        action: Action::Begin,
    });
    let complete = Message::Transaction(TransactionRequest {
        id: original.id,
        lease,
        term: 0,
        action: TransactionAction::Decide {
            transaction: original.clone(),
            outcome: Outcome::Commit,
        },
    });
    let rejected = |message, expected| {
        let reply = send(message);
        let Reply::Error(error) = reply else {
            panic!("unexpected reply: {reply:?}")
        };
        assert_eq!(error.code, expected);
    };
    // A claim without room for the token cannot name a session at all.
    let bare = Message::OpenStream {
        stream,
        nonce: sid.id,
    };
    rejected(bare.clone(), ErrorCode::SessionExpired);
    rejected(claim.clone(), ErrorCode::SessionBusy);
    rejected(delayed.clone(), ErrorCode::SessionBusy);
    let next = descriptor(sid, 2);
    let permit = log.admit().unwrap();
    let ticket = sessions
        .reserve(next.id, 1, SessionKind::Client, permit.authority().unwrap())
        .unwrap();
    finish(&next);
    drop((ticket, permit));
    rejected(claim.clone(), ErrorCode::OldNumber);
    rejected(delayed.clone(), ErrorCode::OldNumber);
    rejected(complete.clone(), ErrorCode::OldNumber);
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..Limits::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    rejected(bare, ErrorCode::SessionExpired);
    rejected(claim, ErrorCode::SessionExpired);
    rejected(delayed, ErrorCode::SessionExpired);
    rejected(complete, ErrorCode::SessionExpired);
    assert!(log.entries().unwrap().is_empty());
    drop(server);
    stop(log, store);
}

#[test]
fn racing_open_replies_are_unique_and_expired_ids_cannot_be_reissued() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let limits = Limits {
        max_sessions: 4,
        ..Limits::default()
    };
    sessions.configure(limits).unwrap();
    let start_together = std::sync::Barrier::new(8);
    let ids = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start_together.wait();
                    sessions.open(SessionKind::Client)
                })
            })
            .collect();
        let mut ids = std::collections::BTreeSet::new();
        for job in jobs {
            match job.join().unwrap() {
                Ok(session) => assert!(ids.insert(session), "Open returned another client's ID"),
                Err(error) => assert_eq!(error.code, ErrorCode::SessionBusy),
            }
        }
        ids
    });
    assert_eq!(ids.len(), 4);
    assert_eq!(metadata(&store, 4), 4);
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    assert_eq!(metadata(&store, 4), 0);
    sessions.configure(limits).unwrap();
    log.checkpoint().unwrap();
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let new = log.sessions().unwrap().open(SessionKind::Client).unwrap();
    assert!(new.id > ids.last().unwrap().id);
    for id in ids {
        assert_eq!(
            log.lookup(descriptor(id, 1).id).unwrap_err().code,
            ErrorCode::SessionExpired
        );
    }
    assert_eq!(metadata(&store, 4), 1);
    stop(log, store);
}

#[test]
fn quiet_gateway_reads_obey_gaps_and_carry_the_prefix_to_the_next_write() {
    use mako_sharding::gateway as core;
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let server = gateway(&store);
    let key = log.sessions().unwrap().open(SessionKind::Gateway).unwrap();
    let network = Network::default();
    let send = |address: &str, kind, sequence, acknowledged, value: &[u8]| {
        network
            .call(
                address,
                Message::NumberedGateway {
                    request: GatewayRequest {
                        client: key.id,
                        sequence,
                        session: 0,
                        kind,
                        target: Some(target()),
                        key: b"item".to_vec(),
                        value: value.to_vec(),
                        forwarded: false,
                    },
                    token: key.token,
                    acknowledged,
                },
                Duration::from_secs(5),
            )
            .unwrap()
    };
    let ok = |reply: Reply| match reply {
        Reply::Gateway(r) if r.outcome == core::COMMITTED => r,
        other => panic!("expected committed reply, received {other:?}"),
    };
    let get = |n, ack| send(server.address(), core::GET, n, ack, &[]);
    let insert = |n, ack| send(server.address(), core::INSERT, n, ack, b"first");
    let first = ok(insert(1, 0));
    assert!(first.op_result);
    let before = log.status().unwrap().durable_sequence;
    assert_eq!(ok(get(128, 0)).value, b"first");
    assert!(matches!(get(129, 0), Reply::Error(e) if e.code == ErrorCode::SessionBusy));
    assert!(matches!(get(1, 0), Reply::Gateway(r) if r.outcome == core::REJECTED));
    assert!(matches!(insert(128, 0), Reply::Gateway(r) if r.outcome == core::REJECTED));
    assert!(matches!(get(2, 2), Reply::Error(e) if e.code == ErrorCode::Invalid));
    assert_eq!(log.status().unwrap().durable_sequence, before);

    let sessions = log.sessions().unwrap();
    let limits = sessions.limits().unwrap();
    sessions
        .configure(Limits {
            window: 1,
            result_bytes: 1,
            ..limits
        })
        .unwrap();
    let before = log.status().unwrap().durable_sequence;
    assert_eq!(ok(get(128, 0)).value, b"first");
    assert!(matches!(get(127, 0), Reply::Error(e) if e.code == ErrorCode::SessionBusy));
    assert_eq!(log.status().unwrap().durable_sequence, before);
    sessions.configure(limits).unwrap();

    // The read has no saved result. A different number can change its answer.
    assert!(ok(send(server.address(), core::PUT, 2, 0, b"second")).op_result);
    assert_eq!(ok(insert(1, 0)), first);
    let before = store.database.persistent().unwrap().metadata().unwrap();
    assert_eq!(ok(get(128, 0)).value, b"second");
    assert_eq!(ok(get(129, 1)).value, b"second");
    assert!(matches!(insert(1, 0), Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert!(matches!(get(130, 0), Reply::Error(e) if e.code == ErrorCode::SessionBusy));
    assert_eq!(
        store.database.persistent().unwrap().metadata().unwrap(),
        before
    );

    // A delayed write carries an older prefix. It must persist the higher
    // prefix without discarding number 2 or its own negative result.
    assert!(!ok(insert(3, 0)).op_result);
    assert_eq!(metadata(&store, 2), 2);
    assert_eq!(metadata(&store, 3), 2);
    drop(server);
    stop(log, store);

    let (log, store) = start(root.path(), false);
    let server = gateway(&store);
    let insert = |n| send(server.address(), core::INSERT, n, 0, b"first");
    assert!(matches!(insert(1), Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert!(!ok(insert(3)).op_result);
    // Seal all known gaps and run through several windows with no journal
    // activity. The next mutation can still retire every earlier number.
    let before = log.status().unwrap().durable_sequence;
    for n in 130..=390 {
        assert_eq!(
            ok(send(server.address(), core::GET, n, n - 1, &[])).value,
            b"second"
        );
    }
    assert_eq!(log.status().unwrap().durable_sequence, before);
    assert!(matches!(insert(3), Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert!(ok(send(server.address(), core::DELETE, 391, 390, &[])).op_result);
    assert!(matches!(insert(390), Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert_eq!(metadata(&store, 2), 1);
    assert_eq!(metadata(&store, 3), 1);
    drop(server);
    stop(log, store);
}

#[test]
fn a_read_beyond_the_seal_window_defers_the_prefix_until_a_write() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let sessions = log.sessions().unwrap();
    let key = sessions.open(SessionKind::Client).unwrap();
    let permit = log.admit().unwrap();
    let term = permit.authority().unwrap();
    let reserve = |n| {
        sessions
            .reserve_body(descriptor(key, n).id, n - 1, SessionKind::Client, term)
            .unwrap()
    };
    let before = log.status().unwrap();
    let n = u64::from(Limits::MAX_WINDOW) + 1;
    let read = reserve(n);
    assert!(read.needs_prefix);
    read.finish_read().unwrap();
    let read_id = read.id;
    drop(read);
    assert_eq!(
        log.lookup(descriptor(key, n - 1).id).unwrap_err().code,
        ErrorCode::OldNumber
    );
    for body in [false, true] {
        assert_eq!(
            sessions
                .check_packet(descriptor(key, n - 1).id, body)
                .unwrap_err()
                .code,
            ErrorCode::OldNumber
        );
    }
    assert!(log.lookup(read_id).unwrap().is_none());
    for seal in [false, true] {
        let error = sessions.never_began(read_id, seal).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteChanged);
        assert!(error.message.contains("try again"));
    }
    assert_eq!(
        log.status().unwrap().durable_sequence,
        before.durable_sequence
    );
    let write = reserve(n + 1);
    assert!(write.needs_prefix);
    sessions.ensure_sealable(&write).unwrap();
    assert_eq!(
        log.status().unwrap().applied.index,
        before.applied.index + 1
    );
    let lost = write.id;
    drop((write, permit));
    stop(log, store);

    let (log, store) = start(root.path(), false);
    assert_eq!(
        log.lookup(descriptor(key, n).id).unwrap_err().code,
        ErrorCode::OldNumber
    );
    assert!(log.sessions().unwrap().never_began(lost, true).unwrap());
    assert_eq!(metadata(&store, 5), 1);
    stop(log, store);
}

#[test]
fn looking_up_a_read_never_seals_it_or_hides_a_later_write() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let mut client = client();
    let mut worker = store.database.worker().unwrap();
    let read = |tx: &mut mako_runtime::client::Transaction<'_, '_>| tx.get(&target(), b"k");
    assert_eq!(client.run(store.clone(), &mut worker, read).unwrap(), None);
    let id = client.last_attempt_id();
    let before = log.status().unwrap().durable_sequence;
    let error = client.resolve(store.clone(), id).unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    assert_eq!(log.status().unwrap().durable_sequence, before);
    assert_eq!(metadata(&store, 5), 0);

    client
        .run(store.clone(), &mut worker, |tx| {
            assert_eq!(read(tx)?, None);
            tx.mutate(&target(), Mutation::Put, b"k", b"v")
        })
        .unwrap();
    let write = client.last_attempt_id();
    assert_eq!(write.attempt, id.attempt + 1);
    assert_eq!(
        client.resolve(store.clone(), write).unwrap(),
        Outcome::Commit
    );
    assert_eq!(
        client
            .run(store.clone(), &mut worker, read)
            .unwrap()
            .unwrap(),
        b"v"
    );
    let last = client.last_attempt_id();
    client.close().unwrap();
    assert_eq!(
        client.resolve(store.clone(), last).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    drop(worker);
    stop(log, store);
}

#[test]
fn current_reads_check_the_closed_time_without_a_vote() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let permit = log.admit().unwrap();
    let at = MakoTimestamp::new(100, 2, 1).unwrap();
    let next = MakoTimestamp::new(100, 3, 1).unwrap();
    let before = log.status().unwrap();
    permit.check_read_time(at).unwrap();
    permit.close_history(at).unwrap();
    for time in [MakoTimestamp::new(100, 1, 1).unwrap(), at] {
        assert_eq!(
            permit.check_read_time(time).unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    permit.check_read_time(next).unwrap();
    assert_eq!(
        log.status().unwrap().durable_sequence,
        before.durable_sequence
    );
    drop(permit);
    stop(log, store);
}
