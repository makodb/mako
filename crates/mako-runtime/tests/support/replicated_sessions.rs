use super::*;
#[cfg(feature = "test-hooks")]
use std::sync::mpsc;
#[path = "session_vote.rs"]
mod vote;
use sto_core::{
    clock::MakoTimestamp,
    protocol::{
        contracts::CommitLog,
        journal::{self, Journal, Member, Outcome, Record, Transaction, TransactionId},
        sessions::{Kind as SessionKind, Limits, SessionKey, Sessions},
    },
};

struct Cluster {
    replicas: Vec<Option<Replica>>,
    root: tempfile::TempDir,
    peers: Vec<Peer>,
}

impl Cluster {
    fn new() -> Self {
        let mut group = Self {
            replicas: Vec::new(),
            root: tempfile::tempdir().unwrap(),
            peers: peers(3),
        };
        for i in 0..3 {
            group.replicas.push(Some(group.open(i, true)));
        }
        group
    }
    fn open(&self, i: usize, create: bool) -> Replica {
        let id = (i + 1) as u16;
        Replica::start(
            &self.root.path().join(format!("rows-{id}")),
            config(self.root.path(), id, &self.peers, create),
        )
    }
    fn elected(&self) -> usize {
        let current = || {
            self.replicas.iter().position(|r| {
                r.as_ref()
                    .is_some_and(|r| r.log.host().unwrap().status().is_leader)
            })
        };
        wait(|| current().is_some());
        current().unwrap()
    }
    fn leader(&self) -> &ReplicatedLog {
        &self.replicas[self.elected()].as_ref().unwrap().log
    }
    fn sessions(&self) -> &dyn Sessions {
        self.leader().sessions().unwrap()
    }
    fn compare(&self) {
        let leader = self.leader().host().unwrap();
        wait(|| {
            let wanted = leader.status().applied;
            let replicas = self.replicas.iter().flatten();
            if !replicas
                .clone()
                .all(|r| r.log.host().unwrap().status().applied == wanted)
            {
                return false;
            }
            // The expiry timer can advance the log between two flushes.
            // Compare bytes only for images bracketed by the same durable position.
            let mut expected = None;
            for r in replicas {
                r.log.flush().unwrap();
                if r.log.materialized_position().unwrap() != wanted {
                    return false;
                }
                let image = r.backing.metadata().unwrap();
                if r.log.materialized_position().unwrap() != wanted {
                    return false;
                }
                if let Some(first) = &expected {
                    assert_eq!(&image, first, "metadata at {wanted:?}");
                } else {
                    expected = Some(image);
                }
            }
            true
        });
    }
    fn rotate(&mut self) {
        self.compare();
        let old = self.elected();
        drop(self.replicas[old].take());
        assert_ne!(old, self.elected());
        self.replicas[old] = Some(self.open(old, false));
        self.compare();
    }

    /// Keep the old thread paused until its replica has actually applied a
    /// transaction from the new leader. A Raft no-op alone cannot hit the fence.
    #[cfg(feature = "test-hooks")]
    fn replace_and_apply(&self, old: &ReplicatedLog, record: Record) {
        self.compare();
        let host = old.host().unwrap();
        let before = host.status();
        assert!(before.is_leader);
        host.set_isolated(true);
        let mut target = before.applied;
        wait(|| {
            let Some(next) = self.replicas.iter().flatten().find(|other| {
                let s = other.log.host().unwrap().status();
                s.node != before.node && s.term > before.term && s.is_leader
            }) else {
                return false;
            };
            match next.log.apply(&record) {
                Ok(_) => {
                    target = next.log.host().unwrap().status().applied;
                    true
                }
                Err(e) if matches!(e.code, ErrorCode::RouteChanged | ErrorCode::Unknown) => false,
                Err(e) => panic!("replacement record: {e}"),
            }
        });
        assert!(target.term > before.term && target.index > before.applied.index);
        host.set_isolated(false);
        wait(|| {
            old.health().unwrap();
            host.status().applied.index >= target.index
        });
        self.compare();
    }
}

/// A transaction which some coordinator registers directly.
fn foreign(session: SessionKey) -> Transaction {
    Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: session.id,
            attempt: 1,
            token: session.token,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(1234, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["local".into()],
            lease: 1,
        }],
    }
}

#[cfg(feature = "test-hooks")]
fn saved_gateway_begin(cluster: &Cluster) -> (SessionKey, GatewayReceipt) {
    use mako_sharding::gateway as core;
    let sessions = cluster.sessions();
    let key = sessions.open(SessionKind::Gateway).unwrap();
    let reply = GatewayReceipt {
        request: GatewayRequest {
            client: key.id,
            sequence: 1,
            session: 0,
            kind: core::BEGIN,
            target: None,
            key: Vec::new(),
            value: Vec::new(),
            forwarded: false,
        },
        response: GatewayResponse {
            client: key.id,
            sequence: 1,
            snapshot_version: mako_sharding::types::NO_SNAPSHOT,
            status: 0,
            outcome: core::COMMITTED,
            op_result: true,
            value: Vec::new(),
        },
    };
    sessions.respond(key.token, reply.clone(), 0, 1).unwrap();
    (key, reply)
}

#[cfg(feature = "test-hooks")]
fn pause_session(log: &ReplicatedLog) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (admitted, ready) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    log.after_next_session_admission(move || {
        admitted.send(()).unwrap();
        // Dropping the sender on a test failure releases the worker too.
        let _ = paused.recv();
    });
    (ready, resume)
}

#[cfg(feature = "test-hooks")]
#[test]
fn an_old_leader_can_apply_a_foreign_record_during_a_gateway_retry() {
    use mako_runtime::{gateway, receiver::RunningShard};
    let cluster = Cluster::new();
    let (key, saved) = saved_gateway_begin(&cluster);
    let tx = foreign(cluster.sessions().open(SessionKind::Client).unwrap());
    let old = cluster.replicas[cluster.elected()].as_ref().unwrap();
    let network = Arc::new(Network::default());
    let server = RunningShard::start_with_gateway(
        old.store.clone(),
        network.clone(),
        &mako_test_ports::address(),
        1,
        1,
        16,
        gateway::Config {
            schema: Replica::schema(),
            endpoints: BTreeMap::new(),
            replicas: BTreeMap::new(),
            workers: 1,
        },
    )
    .unwrap();
    let retry = Message::NumberedGateway {
        request: saved.request.clone(),
        token: key.token,
        acknowledged: 0,
    };
    std::thread::scope(|scope| {
        let (ready, resume) = pause_session(&old.log);
        let address = server.address();
        let reply = scope.spawn(move || network.call(address, retry, Duration::from_secs(60)));
        ready.recv_timeout(Duration::from_secs(20)).unwrap();
        cluster.replace_and_apply(&old.log, Record::Begin(tx));
        resume.send(()).unwrap();
        match reply.join().unwrap().unwrap() {
            Reply::Error(e) => assert_eq!(e.code, ErrorCode::RouteChanged),
            other => panic!("old leader answered a retry: {other:?}"),
        }
    });
    old.log.health().unwrap();
    let sessions = cluster.sessions();
    let permit = sessions.admit_session().unwrap();
    let pin = sessions
        .reserve(foreign(key).id, 0, SessionKind::Gateway, permit.authority().unwrap())
        .unwrap();
    assert_eq!(pin.reply, Some(saved));
}

#[cfg(feature = "test-hooks")]
#[test]
fn an_old_leader_can_apply_a_foreign_record_during_orphan_completion() {
    let cluster = Cluster::new();
    let tx = foreign(cluster.sessions().open(SessionKind::Client).unwrap());
    let old = cluster.leader();
    old.apply(&Record::Begin(tx.clone())).unwrap();
    old.apply(&Record::Decide {
        transaction: tx.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    let (ready, resume) = pause_session(old);
    let sessions = old.sessions().unwrap();
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..Limits::default()
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(20)).unwrap();
    // Only the paused timer should be trying to complete the abort.
    sessions.configure(Limits::default()).unwrap();
    cluster.replace_and_apply(
        old,
        Record::Complete {
            transaction: tx.clone(),
            outcome: Outcome::Abort,
        },
    );
    resume.send(()).unwrap();
    let saved = cluster.leader().lookup(tx.id).unwrap().unwrap();
    assert_eq!(saved.participant.unwrap().outcome, Some(Outcome::Abort));
    old.health().unwrap();
    cluster.compare();
}

#[cfg(feature = "test-hooks")]
#[test]
fn a_gateway_reservation_cannot_return_a_saved_group_reply_without_a_quorum() {
    let cluster = Cluster::new();
    let (key, reply) = saved_gateway_begin(&cluster);
    cluster.compare();
    let leader = cluster.leader();
    let host = leader.host().unwrap();
    let permit = leader.admit().unwrap();
    let term = permit.authority().unwrap();
    let retry = || {
        leader
            .sessions()
            .unwrap()
            .reserve(foreign(key).id, 0, SessionKind::Gateway, term)
    };
    assert_eq!(retry().unwrap().reply.as_ref(), Some(&reply));
    // A previously valid term and local leader flag do not prove the
    // caller can still read this answer.
    host.set_isolated(true);
    let result = retry();
    drop(permit);
    host.set_isolated(false);
    assert_eq!(
        result.err().expect("returned an isolated reply").code,
        ErrorCode::RouteChanged
    );
}

#[test]
fn a_follower_cannot_answer_from_its_gateway_receipt_cache() {
    use mako_sharding::gateway as core;
    let mut cluster = Cluster::new();
    let key = cluster.sessions().open(SessionKind::Gateway).unwrap();
    let tx = foreign(key);
    let request = GatewayRequest {
        client: key.id,
        sequence: 1,
        session: 0,
        kind: core::GET,
        target: Some(target()),
        key: b"cached".to_vec(),
        value: Vec::new(),
        forwarded: false,
    };
    let response = GatewayResponse {
        client: key.id,
        sequence: 1,
        snapshot_version: mako_sharding::types::NO_SNAPSHOT,
        status: 0,
        outcome: core::COMMITTED,
        op_result: true,
        value: b"saved".to_vec(),
    };
    for record in [
        Record::Begin(tx.clone()),
        Record::Prepare {
            transaction: tx.clone(),
            rows: Vec::new(),
            receipt: Some(GatewayReceipt {
                request: request.clone(),
                response: response.clone(),
            }),
        },
        Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
        Record::Complete {
            transaction: tx,
            outcome: Outcome::Commit,
        },
    ] {
        let replica = cluster.replicas[cluster.elected()].as_ref().unwrap();
        vote::apply(&replica.store, &record);
    }
    cluster.compare();
    let follower = cluster.replicas[(cluster.elected() + 1) % 3]
        .as_ref()
        .unwrap();
    let public: &dyn CommitLog = &*follower.log;
    assert_eq!(
        public.gateway_receipt(&request).unwrap_err().code,
        ErrorCode::RouteChanged
    );
    assert_eq!(
        public.gateway_receipt_for(key, &request).unwrap_err().code,
        ErrorCode::RouteChanged
    );
    assert_eq!(
        cluster.leader().gateway_receipt_for(key, &request).unwrap(),
        Some(response.clone())
    );
    cluster.rotate();
    assert_eq!(
        cluster.leader().gateway_receipt_for(key, &request).unwrap(),
        Some(response)
    );
}

#[test]
fn every_session_transition_survives_leader_loss_restart_and_checkpoint() {
    let mut cluster = Cluster::new();
    let limits = Limits {
        window: 2,
        max_sessions: 2,
        ..Limits::default()
    };
    cluster.sessions().configure(limits).unwrap();
    cluster.rotate();
    assert_eq!(cluster.sessions().limits().unwrap(), limits);
    let lost = cluster.sessions().open(SessionKind::Client).unwrap();
    cluster.rotate();
    let session = cluster.sessions().open(SessionKind::Client).unwrap();
    assert!(session.id > lost.id);
    cluster.rotate();
    assert_eq!(
        cluster
            .sessions()
            .open(SessionKind::Client)
            .unwrap_err()
            .code,
        ErrorCode::SessionBusy
    );

    let tx = foreign(session);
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
    for (index, record) in records.iter().enumerate() {
        let replica = cluster.replicas[cluster.elected()].as_ref().unwrap();
        let saved = vote::apply(&replica.store, record);
        if index == 1 {
            // Capture every receipt before the leader's independent cut.
            // A follower still has the full prefix until it too checkpoints.
            cluster.compare();
            let mut expected = replica.backing.metadata().unwrap();
            let cut = cluster.leader().checkpoint().unwrap();
            expected.retain(|(key, _)| {
                key.first() != Some(&1)
                    || u64::from_be_bytes(key[1..].try_into().unwrap()) >= cut.index
            });
            expected.push((vec![6], cut.index.to_be_bytes().to_vec()));
            expected.sort();
            assert_eq!(replica.backing.metadata().unwrap(), expected);
            for peer in cluster.replicas.iter().flatten() {
                assert_eq!(peer.log.checkpoint().unwrap(), cut);
                assert_eq!(peer.backing.metadata().unwrap(), expected);
            }
        }
        cluster.rotate();
        assert_eq!(
            cluster.leader().lookup(tx.id).unwrap().as_ref(),
            Some(&saved)
        );
        assert_eq!(cluster.leader().apply(record).unwrap(), saved);
    }
    cluster.sessions().touch(session, 1).unwrap();
    cluster.rotate();
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    let mut next = tx.clone();
    next.id.attempt = 2;
    {
        let permit = cluster.leader().admit().unwrap();
        let _pin = cluster
            .sessions()
            .reserve(next.id, 1, SessionKind::Client, permit.authority().unwrap())
            .unwrap();
        cluster
            .leader()
            .apply(&Record::Begin(next.clone()))
            .unwrap();
    }
    cluster.rotate();
    for record in &records {
        assert_eq!(
            cluster.leader().apply(record).unwrap_err().code,
            ErrorCode::OldNumber
        );
    }
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap_err().code,
        ErrorCode::OldNumber
    );
    assert!(cluster.leader().lookup(next.id).unwrap().is_some());
    for record in [
        Record::Decide {
            transaction: next.clone(),
            outcome: Outcome::Abort,
        },
        Record::Complete {
            transaction: next.clone(),
            outcome: Outcome::Abort,
        },
    ] {
        cluster.leader().apply(&record).unwrap();
    }
    cluster
        .sessions()
        .configure(Limits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    cluster.sessions().expire_idle().unwrap();
    cluster.rotate();
    assert_eq!(
        cluster.leader().lookup(next.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert!(cluster.leader().entries().unwrap().is_empty());
    cluster.sessions().configure(limits).unwrap();
    assert!(cluster.sessions().open(SessionKind::Client).unwrap().id > session.id);
    cluster.compare();
}

/// Lose a reply with the old proposal still in the log. A term change alone
/// cannot tell the waiter whether its command won.
#[cfg(feature = "test-hooks")]
#[test]
fn unknown_prepare_releases_its_bytes_only_after_durable_replacement() {
    let cluster = Cluster::new();
    let key = cluster.sessions().open(SessionKind::Client).unwrap();
    let old = cluster.elected();
    let replica = cluster.replicas[old].as_ref().unwrap();
    let log = &replica.log;
    let host = log.host().unwrap();
    let mut worker = replica.store.database.worker().unwrap();
    let table = replica.store.table(target().access.table).unwrap();
    let mut participant = worker.begin_participant(0).unwrap();
    let value = vec![7; 256 * 1024];
    participant
        .mutate(&table.tree, 1, mako_storage_api::Mutation::Put, b"discard", &value, false)
        .unwrap();
    participant.lock().unwrap();
    let mut tx = foreign(key);
    tx.commit_time = CommitTime::new(
        participant.timestamp().unwrap(),
        DistributedTerm::new(0).unwrap(),
    );
    log.apply(&Record::Begin(tx.clone())).unwrap();
    participant.validate().unwrap();
    let rows = participant.prepared_rows_for(tx.id, tx.commit_time).unwrap();
    cluster.compare();
    let before = host.status();
    assert_eq!(log.pending_bytes(), 0);
    log.isolate_next_proposal();
    let error = log.apply(&Record::Prepare {
        transaction: tx.clone(),
        rows,
        receipt: None,
    }).unwrap_err();
    assert_eq!(error.code, ErrorCode::Unknown);
    let pending = log.pending_bytes();
    assert!(pending >= value.len());
    let replacement = || {
        cluster.replicas.iter().flatten().find(|other| {
            let s = other.log.host().unwrap().status();
            s.is_leader && s.term > before.term && s.node != before.node
        })
    };
    // The other two voters can change terms again. Retry only the very
    // same decision, requiring a definite acknowledgement from the winner.
    let mut target = before.applied;
    for record in [
        Record::Decide { transaction: tx.clone(), outcome: Outcome::Abort },
        Record::Complete { transaction: tx.clone(), outcome: Outcome::Abort },
    ] {
        wait(|| {
            let Some(next) = replacement() else { return false };
            match next.log.apply(&record) {
                Ok(saved) => {
                    assert_eq!(saved.decision, Some(Outcome::Abort));
                    target = next.log.host().unwrap().status().applied;
                    true
                }
                Err(e) if matches!(e.code, ErrorCode::RouteChanged | ErrorCode::Unknown) => false,
                Err(e) => panic!("replacement decision: {e}"),
            }
        });
    }
    assert!(target.index > before.applied.index && target.term > before.term);
    assert_eq!(log.pending_bytes(), pending);
    assert_eq!(host.status().committed, before.committed);
    host.set_isolated(false);
    wait(|| host.status().applied.index >= target.index && log.pending_bytes() == 0);
    assert_eq!(host.status().checkpoint, raft_host::Position::default());
    assert_eq!(cluster.leader().lookup(tx.id).unwrap().unwrap().decision, Some(Outcome::Abort));
    participant.finish(false).unwrap();
    cluster.compare();
}

/// A replacement can close a completed session. On the old leader its worker
/// might still hold the row. Apply must fence just as for a foreign record.
#[cfg(feature = "test-hooks")]
#[test]
fn a_foreign_close_cannot_retire_a_participant_which_still_owns_rows() {
    let mut cluster = Cluster::new();
    let key = cluster.sessions().open(SessionKind::Client).unwrap();
    let old = cluster.elected();
    {
        let replica = cluster.replicas[old].as_ref().unwrap();
        let log = &replica.log;
        let host = log.host().unwrap();
        let sessions = log.sessions().unwrap();
        let permit = log.admit().unwrap();
        let mut tx = foreign(key);
        let request = sessions
            .reserve(tx.id, 0, SessionKind::Client, permit.authority().unwrap())
            .unwrap();
        let pin = sessions.retain_participant(tx.id).unwrap();
        let mut worker = replica.store.database.worker().unwrap();
        let table = replica.store.table(target().access.table).unwrap();
        let mut participant = worker.begin_participant(0).unwrap();
        participant
            .mutate(
                &table.tree,
                1,
                mako_storage_api::Mutation::Put,
                b"held",
                b"value",
                false,
            )
            .unwrap();
        participant.lock().unwrap();
        tx.commit_time = CommitTime::new(
            participant.timestamp().unwrap(),
            DistributedTerm::new(0).unwrap(),
        );
        log.apply(&Record::Begin(tx.clone())).unwrap();
        participant.validate().unwrap();
        let rows = participant
            .prepared_rows_for(tx.id, tx.commit_time)
            .unwrap();
        log.apply(&Record::Prepare {
            transaction: tx.clone(),
            rows,
            receipt: None,
        })
        .unwrap();
        log.apply(&Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Abort,
        })
        .unwrap();
        log.apply(&Record::Complete {
            transaction: tx,
            outcome: Outcome::Abort,
        })
        .unwrap();
        drop(request);
        cluster.compare();
        let before = host.status();
        host.set_isolated(true);
        let mut closed = before.applied.index;
        wait(|| {
            let Some(next) = cluster.replicas.iter().flatten().find(|other| {
                let s = other.log.host().unwrap().status();
                s.is_leader && s.term > before.term && s.node != before.node
            }) else {
                return false;
            };
            match next.log.sessions().unwrap().close(key) {
                Ok(()) => (),
                Err(e) if e.code == ErrorCode::SessionExpired => (),
                Err(e) if matches!(e.code, ErrorCode::RouteChanged | ErrorCode::Unknown) => {
                    return false
                }
                Err(e) => panic!("replacement close: {e}"),
            }
            closed = next.log.host().unwrap().status().applied.index;
            true
        });
        host.set_isolated(false);
        wait(|| log.health().is_err() || host.status().applied.index >= closed);
        assert!(host.status().applied.index < closed);
        assert!(log
            .health()
            .unwrap_err()
            .message
            .contains("active prepared transactions"));
        participant.finish(false).unwrap();
        drop((pin, permit));
    }
    drop(cluster.replicas[old].take());
    cluster.replicas[old] = Some(cluster.open(old, false));
    cluster.compare();
    assert_eq!(
        cluster.leader().lookup(foreign(key).id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
}

/// Opening, expiring and answering hold nothing in memory that a new leader
/// could contradict. Only a transaction does.
#[cfg(feature = "test-hooks")]
#[test]
fn a_leader_which_is_replaced_during_session_work_stays_usable() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cluster = Cluster::new();
    let session = on_elected(&cluster.replicas, |_, r| {
        r.log.sessions().unwrap().open(SessionKind::Client)
    });
    // The order between the end of the old work and the first record of the
    // new leader is up to the scheduler, so try it several times.
    for attempt in 1..=5 {
        let (old, followers) = retry_aborted(|| request_leader(&cluster.replicas));
        let log = &cluster.replicas[old].as_ref().unwrap().log;
        let host = log.host().unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let stop = Stop(&done);
            // Many of these wait for a majority when the leader loses it.
            for _ in 0..64 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        if log.sessions().unwrap().touch(session, 1).is_err() {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(100));
            host.set_isolated(true);
            drop(followers);
            let next = || {
                cluster.replicas.iter().enumerate().position(|(i, r)| {
                    let status = r.as_ref().unwrap().log.host().unwrap().status();
                    i != old && status.is_leader
                })
            };
            wait(|| next().is_some());
            let mut tx = foreign(session);
            tx.id.attempt = attempt;
            let begin = Record::Begin(tx);
            let mut writer = None;
            wait(|| {
                let Some(i) = next() else { return false };
                let new = &cluster.replicas[i].as_ref().unwrap().log;
                if new.apply(&begin).is_err() {
                    return false;
                }
                writer = Some(new);
                true
            });
            let new = writer.unwrap();
            host.set_isolated(false);
            let applied = |log: &ReplicatedLog| log.host().unwrap().status().applied.index;
            wait(|| {
                log.health().unwrap();
                applied(log) >= applied(new)
            });
            drop(stop);
        });
        log.health().unwrap();
        cluster.compare();
    }
}

#[path = "gateway_reads.rs"]
mod gateway_reads;

#[test]
fn gateway_read_cost_on_three_servers() {
    let group = Cluster::new();
    let leader = group.replicas[group.elected()].as_ref().unwrap();
    gateway_reads::exercise(&leader.store, target(), Replica::schema(), || {
        group.compare();
        group
            .replicas
            .iter()
            .flatten()
            .map(|r| gateway_reads::counts(&r.store, r.log.status().unwrap()))
            .collect()
    });
}

#[cfg(feature = "test-hooks")]
#[test]
fn standalone_scan_bounds_the_initial_majority_wait_by_its_call_deadline() {
    let cluster = Cluster::new();
    let leader = cluster.replicas[cluster.elected()].as_ref().unwrap();
    let mut worker = leader.store.database.worker().unwrap();
    let mut client = Client::new(
        Arc::new(Network::default()),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_millis(200),
    )
    .unwrap();
    let host = leader.log.host().unwrap();
    host.set_isolated(true);
    let start = Instant::now();
    let result = client.scan(
        leader.store.clone(),
        &mut worker,
        &target(),
        (Bound::Unbounded, Bound::Unbounded),
        false,
        2,
    );
    let elapsed = start.elapsed();
    host.set_isolated(false);
    let error = result.unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    // Leave room for scheduling while distinguishing the five-second
    // replica deadline from the scan's shared 200 ms call budget.
    assert!(
        elapsed < Duration::from_secs(1),
        "scan blocked for {elapsed:?}"
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn a_read_losing_quorum_after_observation_cannot_return_its_old_value() {
    use mako_runtime::{gateway, receiver::RunningShard};
    use mako_sharding::gateway as core;
    let mut cluster = Cluster::new();
    let old = cluster.replicas[cluster.elected()].as_ref().unwrap();
    let key = cluster.sessions().open(SessionKind::Gateway).unwrap();
    let request = |kind, sequence, acknowledged, value: &[u8]| Message::NumberedGateway {
        request: GatewayRequest {
            client: key.id,
            sequence,
            session: 0,
            kind,
            target: Some(target()),
            key: b"k".to_vec(),
            value: value.to_vec(),
            forwarded: false,
        },
        token: key.token,
        acknowledged,
    };
    let network = Arc::new(Network::default());
    let serve = |replica: &Replica| {
        RunningShard::start_with_gateway(
            replica.store.clone(),
            network.clone(),
            &mako_test_ports::address(),
            2,
            1,
            16,
            gateway::Config {
                schema: Replica::schema(),
                endpoints: BTreeMap::new(),
                replicas: BTreeMap::new(),
                workers: 1,
            },
        )
        .unwrap()
    };
    let server = serve(old);
    let call = |server: &RunningShard, request| {
        network
            .call(server.address(), request, Duration::from_secs(20))
            .unwrap()
    };
    let delete = request(core::DELETE, 1, 0, &[]);
    let insert = request(core::INSERT, 2, 0, b"first");
    let get = |server: &RunningShard| call(server, request(core::GET, 3, 1, &[]));
    assert!(matches!(call(&server, delete.clone()), Reply::Gateway(r)
        if r.outcome == core::COMMITTED && !r.op_result));
    let Reply::Gateway(saved) = call(&server, insert.clone()) else {
        panic!("missing first insert reply");
    };
    assert_eq!(saved.outcome, core::COMMITTED);
    assert!(saved.op_result);
    assert!(matches!(get(&server), Reply::Gateway(r)
        if r.outcome == core::COMMITTED && r.value == b"first"));
    assert!(
        matches!(call(&server, delete.clone()), Reply::Error(e) if e.code == ErrorCode::OldNumber)
    );
    let mut worker = old.store.database.worker().unwrap();
    let mut client = old.client();
    let mut tx = client.begin(old.store.clone(), &mut worker).unwrap();
    assert_eq!(tx.get(&target(), b"k").unwrap().unwrap(), b"first");
    assert_eq!(
        tx.scan(&target(), Bound::Unbounded, Bound::Unbounded, false, 2)
            .unwrap()[0]
            .value,
        b"first"
    );
    cluster.compare();
    let before = old.transactions();
    let host = old.log.host().unwrap();
    let original = host.status();
    host.set_isolated(true);
    let result = tx.commit();
    let retry = get(&server);
    host.set_isolated(false);
    let error = result.unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    assert!(matches!(retry, Reply::Error(e)
        if e.code == ErrorCode::RouteChanged && e.message.contains("try again")));
    drop((server, worker));
    // The isolated host can still claim its old term immediately after
    // healing. Wait for the replacement leader's entry before taking a cut.
    wait(|| {
        let status = host.status();
        status.term > original.term && status.applied.index > original.applied.index
    });
    cluster.compare();
    assert_eq!(old.transactions(), before);

    let current = cluster.replicas[cluster.elected()].as_ref().unwrap();
    // The replacement has no registration for this read. An explicit
    // question from the originating client must never turn it into a Seal.
    let before = current.log.host().unwrap().status().applied;
    let error = client
        .resolve(current.store.clone(), client.last_attempt_id())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    assert_eq!(current.log.host().unwrap().status().applied, before);
    current.put(b"k", b"second");
    let server = serve(current);
    let before = current.transactions();
    assert!(matches!(get(&server), Reply::Gateway(r)
        if r.outcome == core::COMMITTED && r.value == b"second"));
    assert_eq!(current.transactions(), before);
    // Redelivering the GET carries the same prefix after failover. The
    // unacknowledged INSERT must replay its positive result even though a
    // new INSERT would now fail. Its logged Touch also persists prefix 1.
    assert!(matches!(call(&server, delete), Reply::Error(e) if e.code == ErrorCode::OldNumber));
    assert!(matches!(call(&server, insert), Reply::Gateway(r) if r == saved));
    assert!(matches!(get(&server), Reply::Gateway(r) if r.value == b"second"));
    drop(server);
    cluster.rotate();
    assert_eq!(
        cluster.sessions().gateway_group(key, 1).unwrap_err().code,
        ErrorCode::OldNumber
    );
    assert_eq!(cluster.sessions().gateway_group(key, 2).unwrap(), 0);
}
