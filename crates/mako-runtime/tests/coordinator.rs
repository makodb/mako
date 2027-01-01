#![cfg(feature = "native-storage")]
#[path = "support/test_store.rs"]
mod test_store;
use test_store::TestStore;

use mako_runtime::{
    client::{Client, Target},
    receiver::RunningShard,
    rpc::Network,
    storage::{MemoryLog, Store},
    wire::*,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;

use mako_test_ports::address;
fn target(owner: u32) -> Target {
    Target {
        owner,
        log_id: 1,
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
    }
}
fn store(owner: u32) -> TestStore {
    let store = Store::new(owner, false, Arc::new(MemoryLog::new(owner))).unwrap();
    let mut loader = store.database.worker().unwrap();
    store
        .open(&mut loader, target(owner).access.table, 1)
        .unwrap();
    TestStore(store)
}

#[test]
fn native_coordinator_commits_across_shards_and_releases_remote_body_errors() {
    let local = store(0);
    let remote = store(1);
    let network = Arc::new(Network::default());
    let endpoint = address();
    let _receiver =
        RunningShard::start(remote.clone(), network.clone(), &endpoint, 2, 1, 8).unwrap();
    let mut client = Client::new(
        network,
        BTreeMap::from([(1, endpoint)]),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = local.database.worker().unwrap();
    client
        .run(local.clone(), &mut worker, |tx| {
            tx.mutate(&target(0), Mutation::Put, b"a", b"local")?;
            tx.mutate(&target(1), Mutation::Put, b"b", b"remote")?;
            assert_eq!(
                tx.get(&target(1), b"b")?.as_deref(),
                Some(b"remote".as_slice())
            );
            Ok(())
        })
        .unwrap();
    client
        .run(local.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target(0), b"a")?.as_deref(),
                Some(b"local".as_slice())
            );
            assert_eq!(
                tx.get(&target(1), b"b")?.as_deref(),
                Some(b"remote".as_slice())
            );
            let rows = tx.scan(&target(1), Bound::Unbounded, Bound::Unbounded, false, 8)?;
            assert_eq!(rows[0].key, b"b");
            Ok(())
        })
        .unwrap();
    let result: Result<()> = client.run(local.clone(), &mut worker, |tx| {
        tx.mutate(&target(0), Mutation::Put, b"a", b"aborted")?;
        tx.mutate(&target(1), Mutation::Put, b"b", b"aborted")?;
        tx.get(&target(1), b"b")?; // Flush and retain real remote write locks.
        Err(Error::new(ErrorCode::Invalid, "application rejected body"))
    });
    assert_eq!(result.unwrap_err().code, ErrorCode::Invalid);
    let cut = remote.epochs.cut().unwrap();
    assert!(remote.epochs.drained(cut).unwrap());
    client
        .run(local.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target(0), b"a")?.as_deref(),
                Some(b"local".as_slice())
            );
            assert_eq!(
                tx.get(&target(1), b"b")?.as_deref(),
                Some(b"remote".as_slice())
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn ignoring_a_remote_operation_error_cannot_commit_a_partial_local_body() {
    let local = store(0);
    let remote = store(1);
    let network = Arc::new(Network::default());
    let endpoint = address();
    let _receiver = RunningShard::start(remote.clone(), network.clone(), &endpoint, 2, 1, 8).unwrap();
    let mut client = Client::new(
        network,
        BTreeMap::from([(1, endpoint)]),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = local.database.worker().unwrap();
    let mut tx = client.begin(local.clone(), &mut worker).unwrap();
    tx.mutate(&target(0), Mutation::Put, b"key", b"must abort")
        .unwrap();
    let mut missing = target(1);
    missing.access.table.table = 999;
    assert!(tx.get(&missing, b"key").is_err());
    assert!(tx.commit().is_err());
    client
        .run(local.clone(), &mut worker, |tx| {
            assert_eq!(tx.get(&target(0), b"key")?, None);
            Ok(())
        })
        .unwrap();
}

#[test]
fn failed_abort_is_reported_as_unknown_and_fences_the_client_immediately() {
    check_failed_cleanup(true, false);
    check_failed_cleanup(false, false);
}

#[test]
fn a_retryable_read_error_cannot_hide_an_unconfirmed_abort() {
    check_failed_cleanup(false, true);
}

fn check_failed_cleanup(write: bool, interrupt_read: bool) {
    use mako_runtime::rpc::RpcServer;
    let local = store(0);
    let network = Arc::new(Network::default());
    let server = RpcServer::start(
        &network,
        &mako_test_ports::address(),
        move |message, respond| match message {
            Message::OpenStream { .. } => respond(Reply::OpenStream(Ok(400))),
            Message::Participant(request) => {
                let result = match request.action {
                    Action::Get { .. } if interrupt_read => {
                        Err(Error::new(ErrorCode::RouteChanged, "leader changed"))
                    }
                    Action::Get { .. } => Ok(Value::Point {
                        value: Some(b"read".to_vec()),
                        commit_time: CommitTime::new(
                            MakoTimestamp::new(1, 0, 1).unwrap(),
                            DistributedTerm::new(0).unwrap(),
                        ),
                    }),
                    Action::Timestamp => Ok(Value::Timestamp(
                        sto_core::clock::MakoTimestamp::new(10, 0, 1).unwrap(),
                    )),
                    Action::Validate | Action::Abort => {
                        Err(Error::new(ErrorCode::Conflict, "injected phase rejection"))
                    }
                    _ => Err(Error::new(ErrorCode::Invalid, "unexpected action")),
                };
                respond(Reply::Participant(Response {
                    identity: request.identity,
                    result,
                }));
            }
            _ => respond(Reply::Error(Error::new(
                ErrorCode::Invalid,
                "unexpected message",
            ))),
        },
    )
    .unwrap();
    let mut client = Client::new(
        network,
        BTreeMap::from([(1, server.address().into())]),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = local.database.worker().unwrap();
    let result = client.run(local.clone(), &mut worker, |tx| {
        if write {
            tx.mutate(&target(0), Mutation::Put, b"key", b"pending")?;
        }
        let read = tx.get(&target(1), b"key");
        if interrupt_read {
            assert_eq!(read.as_ref().unwrap_err().code, ErrorCode::RouteChanged);
        }
        assert!(read?.is_some());
        Ok(())
    });
    let error = result.unwrap_err();
    if write {
        assert_eq!(error.code, ErrorCode::Unknown);
    } else {
        assert_eq!(error.code, ErrorCode::Transport);
        assert!(error.message.contains("try again on a new stream"));
        assert!(client.is_fenced());
        let lookup = client
            .resolve(local.clone(), client.last_attempt_id())
            .unwrap_err();
        assert_eq!(lookup.code, ErrorCode::Transport);
        assert!(lookup.message.contains("try again on a new stream"));
        assert!(client.is_fenced());
    }
    assert_eq!(
        client
            .run(local.clone(), &mut worker, |_| Ok(()))
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    let cut = local.epochs.cut().unwrap();
    assert!(!local.epochs.drained(cut).unwrap());
}

#[test]
fn global_lock_barrier_rejects_point_absence_and_scan_write_skew() {
    for mode in ["point", "absence", "scan"] {
        let stores = [store(0), store(1)];
        let network = Arc::new(Network::default());
        let servers: Vec<_> = stores
            .iter()
            .map(|store| {
                RunningShard::start(Arc::clone(store), network.clone(), &mako_test_ports::address(), 2, 2, 16)
                    .unwrap()
            })
            .collect();
        let endpoints = BTreeMap::from([
            (0, servers[0].address().to_owned()),
            (1, servers[1].address().to_owned()),
        ]);
        let mut loader = stores[0].database.worker().unwrap();
        let mut initializer = Client::new(
            network.clone(),
            endpoints.clone(),
            Stream { node: 0, worker: 1 },
            0,
            Duration::from_secs(5),
        )
        .unwrap();
        initializer
            .run(stores[0].clone(), &mut loader, |tx| {
                if mode == "point" {
                    tx.mutate(&target(0), Mutation::Put, b"x", b"0")?;
                }
                tx.mutate(&target(1), Mutation::Put, b"y", b"0")
            })
            .unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut threads = Vec::new();
        for owner in 0..2u32 {
            let local = stores[owner as usize].clone();
            let network = network.clone();
            let endpoints = endpoints.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                let mut worker = local.database.worker().unwrap();
                let mut client = Client::new(
                    network,
                    endpoints,
                    Stream {
                        node: owner,
                        worker: 0,
                    },
                    0,
                    Duration::from_secs(5),
                )
                .unwrap();
                let mut tx = client.begin(local, &mut worker).unwrap();
                if owner == 0 {
                    if mode == "scan" {
                        assert!(tx
                            .scan(
                                &target(0),
                                Bound::Included(b"a".to_vec()),
                                Bound::Excluded(b"z".to_vec()),
                                false,
                                8
                            )
                            .unwrap()
                            .is_empty());
                    } else {
                        assert_eq!(
                            tx.get(&target(0), b"x").unwrap().as_deref(),
                            if mode == "point" {
                                Some(b"0".as_slice())
                            } else {
                                None
                            }
                        );
                    }
                    tx.mutate(&target(1), Mutation::Put, b"y", b"1").unwrap();
                } else {
                    assert_eq!(
                        tx.get(&target(1), b"y").unwrap().as_deref(),
                        Some(b"0".as_slice())
                    );
                    tx.mutate(&target(0), Mutation::Put, b"x", b"1").unwrap();
                }
                barrier.wait();
                match tx.commit() {
                    Ok(()) => true,
                    Err(error) => {
                        assert_eq!(error.code, ErrorCode::Conflict, "{mode}: {error}");
                        false
                    }
                }
            }));
        }
        let commits = threads
            .into_iter()
            .map(|thread| usize::from(thread.join().unwrap()))
            .sum::<usize>();
        assert!(commits < 2, "{mode} admitted a serialization cycle");
        initializer
            .run(stores[0].clone(), &mut loader, |tx| {
                tx.mutate(&target(0), Mutation::Put, b"x", b"after conflict")?;
                tx.mutate(&target(1), Mutation::Put, b"y", b"after conflict")
            })
            .unwrap();
    }
}

#[test]
fn a_busy_discovery_health_snapshot_does_not_refuse_an_authoritative_completion() {
    struct Log(MemoryLog);
    impl sto_core::protocol::journal::Journal for Log {
        fn durable(&self) -> bool {
            false
        }
        fn apply(
            &self,
            record: &sto_core::protocol::journal::Record,
        ) -> Result<sto_core::protocol::journal::Entry> {
            self.0.apply(record)
        }
        fn lookup(
            &self,
            id: sto_core::protocol::journal::TransactionId,
        ) -> Result<Option<sto_core::protocol::journal::Entry>> {
            self.0.lookup(id)
        }
        fn entries(&self) -> Result<Vec<sto_core::protocol::journal::Entry>> {
            self.0.entries()
        }
    }
    impl mako_runtime::storage::CommitLog for Log {
        fn append(&self, _: &[u8], _: CommitTime) -> Result<()> {
            panic!("obsolete row log");
        }
        fn replica_status(&self, owner: u32) -> ReplicaStatus {
            ReplicaStatus {
                owner,
                group: None,
                leader: true,
                term: 0,
                healthy: false,
                stalled: None,
                durable_receipts: false,
                ..ReplicaStatus::default()
            }
        }
        // The blocking health/admission checks remain successful. A nonblocking
        // discovery probe can report false simply because apply owns its mutex.
    }
    let local = TestStore(Store::new(0, false, Arc::new(Log(MemoryLog::new(0)))).unwrap());
    let mut worker = local.database.worker().unwrap();
    local.open(&mut worker, target(0).access.table, 1).unwrap();
    let mut client = Client::new(
        Arc::new(Network::default()),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    client
        .run(local.clone(), &mut worker, |tx| {
            tx.mutate(&target(0), Mutation::Put, b"key", b"committed")
        })
        .unwrap();
    client
        .run(local.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target(0), b"key")?.as_deref(),
                Some(b"committed".as_slice())
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn quiet_read_still_validates_points_absence_and_scan_predicates() {
    for mode in ["point", "absence", "scan"] {
        let local = store(0);
        let network = Arc::new(Network::default());
        let client = |worker| {
            Client::new(
                network.clone(),
                BTreeMap::new(),
                Stream { node: 0, worker },
                0,
                Duration::from_secs(5),
            )
            .unwrap()
        };
        let mut reader = client(1);
        let mut writer = client(2);
        let mut observed = local.database.worker().unwrap();
        if mode == "point" {
            writer
                .run(local.clone(), &mut observed, |tx| {
                    tx.mutate(&target(0), Mutation::Put, b"k", b"first")
                })
                .unwrap();
        }
        let mut tx = reader.begin(local.clone(), &mut observed).unwrap();
        if mode == "scan" {
            assert!(tx
                .scan(&target(0), Bound::Unbounded, Bound::Unbounded, false, 8)
                .unwrap()
                .is_empty());
        } else {
            assert_eq!(
                tx.get(&target(0), b"k").unwrap(),
                (mode == "point").then(|| b"first".to_vec())
            );
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut update = local.database.worker().unwrap();
                writer
                    .run(local.clone(), &mut update, |tx| {
                        tx.mutate(&target(0), Mutation::Put, b"k", b"second")
                    })
                    .unwrap();
            });
        });
        let before = local.journal.entries().unwrap();
        assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Conflict, "{mode}");
        assert_eq!(local.journal.entries().unwrap(), before);
        assert!(!reader.is_fenced());
        assert_eq!(
            reader
                .run(local.clone(), &mut observed, |tx| tx.get(&target(0), b"k"))
                .unwrap()
                .unwrap(),
            b"second"
        );
    }
}

#[test]
fn only_a_standalone_scan_restarts_after_a_lost_page() {
    check_scan_retry(0);
}

#[test]
fn standalone_scan_confirms_an_interrupted_release_before_retrying() {
    check_scan_retry(1);
}

#[test]
fn standalone_scan_stays_fenced_if_release_cannot_be_confirmed() {
    check_scan_retry(2);
}

fn check_scan_retry(lost_releases: usize) {
    use mako_runtime::rpc::RpcServer;
    let local = store(0);
    let remote = store(1);
    let network = Arc::new(Network::default());
    let server = RunningShard::start(remote.clone(), network.clone(), &mako_test_ports::address(), 2, 2, 16).unwrap();
    let destination = server.address().to_owned();
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let attempts = history.clone();
    let releases = Arc::new(std::sync::Mutex::new(Vec::new()));
    let cleanup = releases.clone();
    let forward = network.clone();
    let mut proxy = RpcServer::start(&network, &mako_test_ports::address(), move |msg, respond| {
        let drop_release = match &msg {
            Message::Participant(r) if matches!(r.action, Action::Abort) => {
                let mut seen = cleanup.lock().unwrap();
                seen.push(r.clone());
                seen.len() <= lost_releases
            }
            _ => false,
        };
        let drop_reply = if let Message::Participant(Request {
            identity,
            action: Action::Scan { .. },
            ..
        }) = &msg
        {
            let mut seen = attempts.lock().unwrap();
            seen.push(identity.attempt);
            matches!(seen.len(), 1 | 3 | 4)
        } else {
            false
        };
        let forward = forward.clone();
        let destination = destination.clone();
        std::thread::spawn(move || {
            let answer = forward
                .call(&destination, msg, Duration::from_secs(3))
                .unwrap();
            if drop_release {
                assert!(matches!(
                    answer,
                    Reply::Participant(Response { result: Ok(_), .. })
                ));
                respond(Reply::Error(Error::new(
                    ErrorCode::Transport,
                    "lost release reply",
                )));
            } else if drop_reply {
                assert!(matches!(
                    answer,
                    Reply::Participant(Response {
                        result: Ok(Value::Scan { .. }),
                        ..
                    })
                ));
                respond(Reply::Error(Error::new(
                    ErrorCode::Transport,
                    "lost scan reply",
                )));
            } else {
                respond(answer);
            }
        });
    })
    .unwrap();
    let mut client = Client::new(
        network,
        BTreeMap::from([(1, proxy.address().to_owned())]),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = local.database.worker().unwrap();
    client
        .run(local.clone(), &mut worker, |tx| {
            tx.mutate(&target(1), Mutation::Put, b"k", b"v")
        })
        .unwrap();
    let mut scan = |client: &mut Client| {
        client.scan(
            local.clone(),
            &mut worker,
            &target(1),
            (Bound::Unbounded, Bound::Unbounded),
            false,
            2,
        )
    };
    let result = scan(&mut client);
    if lost_releases > 0 {
        let seen = releases.lock().unwrap();
        assert_eq!(seen[0], seen[1]);
        assert_eq!(seen[0].identity.attempt, 2);
        assert_eq!(seen.len(), if lost_releases == 1 { 3 } else { 2 });
    }
    if lost_releases == 2 {
        for error in [result.unwrap_err(), scan(&mut client).unwrap_err()] {
            assert_eq!(error.code, ErrorCode::Transport);
            assert!(error.message.contains("try again on a new stream"));
        }
        assert!(client.is_fenced());
        assert_eq!(*history.lock().unwrap(), [2]);
        assert_eq!(releases.lock().unwrap().len(), 2);
        proxy.shutdown();
        return;
    }
    let rows = result.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, b"v");
    let mut bodies = 0;
    let error = client
        .run(local.clone(), &mut worker, |tx| {
            bodies += 1;
            assert_eq!(tx.get(&target(0), b"absent")?, None);
            tx.scan(&target(1), Bound::Unbounded, Bound::Unbounded, false, 2)
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    assert_eq!(bodies, 1);
    assert_eq!(*history.lock().unwrap(), [2, 3, 4]);
    assert!(!client.is_fenced());
    let mut tx = client.begin(local.clone(), &mut worker).unwrap();
    let error = tx
        .scan(&target(1), Bound::Unbounded, Bound::Unbounded, false, 2)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    tx.abort().unwrap();
    assert_eq!(*history.lock().unwrap(), [2, 3, 4, 5]);
    proxy.shutdown();
}
