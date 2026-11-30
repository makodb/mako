use super::*;
use crate::{
    receiver::{LocalTransport, ParticipantService},
    rpc::Network,
    storage::MemoryLog,
};
use std::{path::PathBuf, time::Duration};
use sto_core::protocol::journal::{self, Member, Record, Transaction, TransactionId};

#[path = "scoped_read_view_tests.rs"]
mod scoped;
#[path = "connection_lease_tests.rs"]
mod connections;

#[test]
fn historical_wire_requests_cannot_join_a_certified_participant() {
    for capture in [
        Action::CaptureReadView { owner: 0 },
        Action::CaptureScopedReadView {
            owner: 0,
            scope: sto_core::protocol::write_reservations::Scope::new(1, b"a".to_vec()).unwrap(),
        },
    ] {
        let fixture = Fixture::new();
        let lease = fixture.open(47);
        fixture.op(lease, 1, capture);
        let Reply::Participant(reply) = fixture.call(Message::Participant(Request {
            stream: stream(),
            identity: Identity {
                incarnation: lease,
                attempt: 1,
                sequence: 2,
                term: 0,
            },
            action: Action::SnapshotGet {
                access: access(),
                key: b"a".to_vec(),
                timestamp: sto_core::clock::MakoTimestamp::new(1 << 60, 0, 1).unwrap(),
            },
        })) else {
            panic!("participant response")
        };
        let error = reply.result.unwrap_err();
        assert_eq!(error.code, ErrorCode::Invalid);
        // The participant must refuse before reaching the log's unsupported
        // history reader, and must release any scoped reader claim on abort.
        assert_eq!(error.message, "snapshot participant is read-only");
        assert_eq!(fixture.store.writer_claims.reader_count(), 0);
        fixture.cleanup();
    }
}

#[test]
fn scoped_capture_refuses_foreign_keys_before_access() {
    let fixture = Fixture::new();
    let lease = fixture.open(47);
    fixture.op(
        lease,
        1,
        Action::CaptureScopedReadView {
            owner: 0,
            scope: sto_core::protocol::write_reservations::Scope::new(1, b"a".to_vec()).unwrap(),
        },
    );
    let Reply::Participant(reply) = fixture.call(Message::Participant(Request {
        stream: stream(),
        identity: Identity {
            incarnation: lease,
            attempt: 1,
            sequence: 2,
            term: 0,
        },
        action: Action::Get {
            access: access(),
            key: b"b".to_vec(),
        },
    })) else {
        panic!("participant response")
    };
    assert_eq!(reply.result.unwrap_err().code, ErrorCode::Invalid);
    assert_eq!(fixture.store.writer_claims.reader_count(), 0);
    fixture.cleanup();
}

struct Fixture {
    path: PathBuf,
    store: Arc<Store>,
    transport: LocalTransport,
    endpoint: String,
}
impl Fixture {
    fn new() -> Self {
        Self::with_log(Arc::new(MemoryLog::new(0)))
    }
    fn with_log(log: Arc<dyn crate::storage::CommitLog>) -> Self {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("owned read RPC fixture: {}", path.display());
        let database = mako_storage_rocksdb::database(&path, 0, true).unwrap();
        let store = Store::with_engine(0, false, log, database).unwrap();
        let mut worker = store.database.worker().unwrap();
        let table = store.open(&mut worker, access().table, 1).unwrap();
        let mut seed = worker.begin().unwrap();
        seed.put(&table.tree, b"a", b"old-a").unwrap();
        seed.put(&table.tree, b"b", b"old-b").unwrap();
        seed.commit().unwrap();
        drop(worker);
        let network = Arc::new(Network::default());
        let service = ParticipantService::for_store(&store, network.clone()).unwrap();
        let endpoint = service.endpoint(&store).unwrap();
        let transport = LocalTransport {
            service,
            network,
            endpoint: endpoint.clone(),
            owner: 0,
        };
        Self {
            path,
            store,
            transport,
            endpoint,
        }
    }
    fn call(&self, message: Message) -> Reply {
        self.transport
            .network
            .call(&self.endpoint, message, Duration::from_secs(5))
            .unwrap()
    }
    fn open(&self, nonce: u64) -> u64 {
        let Reply::OpenStream(Ok(lease)) = self.call(Message::OpenStream {
            stream: stream(),
            nonce,
        }) else {
            panic!("open stream failed")
        };
        lease
    }
    fn op(&self, lease: u64, sequence: u64, action: Action) -> Value {
        let Reply::Participant(reply) = self.call(Message::Participant(Request {
            stream: stream(),
            identity: Identity {
                incarnation: lease,
                attempt: 1,
                sequence,
                term: 0,
            },
            action,
        })) else {
            panic!("participant response")
        };
        reply.result.unwrap()
    }
    fn export(&self, lease: u64) -> Id {
        assert_eq!(
            self.op(lease, 1, Action::CaptureReadView { owner: 0 }),
            Value::Done
        );
        let Value::ReadView(check) = self.op(lease, 2, Action::CheckReadView { owner: 0 }) else {
            panic!("view check")
        };
        assert!(check.is_current());
        let Value::OwnedReadView(id) = self.op(lease, 3, Action::ExportReadView { owner: 0 })
        else {
            panic!("export")
        };
        id
    }
    fn view(&self, id: Id, action: ReadViewAction) -> Result<ReadViewValue> {
        let Reply::ReadView(reply) = self.call(Message::ReadView(ReadViewRequest { id, action }))
        else {
            panic!("read-view response")
        };
        assert_eq!(reply.id, id);
        reply.result
    }
    fn tx(&self, id: TransactionId, lease: u64, action: TransactionAction) -> TransactionValue {
        let Reply::Transaction(reply) = self.call(Message::Transaction(TransactionRequest {
            id,
            lease,
            term: 0,
            action,
        })) else {
            panic!("transaction response")
        };
        assert_eq!(reply.id, id);
        reply.result.unwrap()
    }
    fn complete(&self, nonce: u64, lease: u64, outcome: Outcome, before_decide: impl FnOnce()) {
        let id = TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: nonce,
            attempt: 1,
        };
        let TransactionValue::Locked { timestamp, durable } =
            self.tx(id, lease, TransactionAction::Lock)
        else {
            panic!("lock")
        };
        let transaction = Transaction {
            version: journal::VERSION,
            id,
            commit_time: sto_core::clock::distributed::CommitTime::new(
                timestamp,
                sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
            ),
            durable,
            members: vec![Member {
                owner: 0,
                endpoints: vec![self.endpoint.clone()],
                lease,
            }],
        };
        self.store
            .journal
            .apply(&Record::Begin(transaction.clone()))
            .unwrap();
        assert_eq!(
            self.tx(id, lease, TransactionAction::Prepare(transaction.clone())),
            TransactionValue::Prepared
        );
        self.store
            .journal
            .apply(&Record::Decide {
                transaction: transaction.clone(),
                outcome,
            })
            .unwrap();
        before_decide();
        for _ in 0..2 {
            assert_eq!(
                self.tx(
                    id,
                    lease,
                    TransactionAction::Decide {
                        transaction: transaction.clone(),
                        outcome
                    }
                ),
                TransactionValue::Completed(outcome)
            );
        }
    }
    fn elapse(&self, millis: u64) {
        let _registry = self.store.read_views.registry.lock();
        self.store
            .read_views
            .offset
            .fetch_add(millis, std::sync::atomic::Ordering::AcqRel);
    }
    fn cleanup(self) {
        self.store.shutdown();
        let path = self.path.clone();
        drop(self);
        std::fs::remove_dir_all(path).unwrap();
    }
}
fn stream() -> Stream {
    Stream { node: 0, worker: 0 }
}
fn access() -> Access {
    Access {
        table: TableKey {
            table: 1,
            warehouse: 0,
        },
        route: None,
    }
}
fn get() -> ReadViewAction {
    ReadViewAction::Get {
        access: access(),
        key: b"a".to_vec(),
    }
}
fn stage() -> Action {
    Action::Stage {
        writes: vec![Write {
            access: access(),
            mutation: Mutation::Put,
            key: b"a".to_vec(),
            value: b"new-a".to_vec(),
        }],
    }
}

#[test]
fn known_commit_with_failed_export_is_distinct_from_an_unknown_outcome() {
    use crate::client::Client;
    use std::collections::BTreeMap;
    let fixture = Fixture::new();
    let mut client = Client::new(
        fixture.transport.network.clone(),
        BTreeMap::new(),
        stream(),
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = fixture.store.database.worker().unwrap();
    let mut tx = client.begin(fixture.store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    let target = Target {
        owner: 0,
        access: access(),
        log_id: 1,
    };
    tx.mutate(&target, Mutation::Put, b"a", b"committed")
        .unwrap();
    // Close the leased snapshot before activation. The durable transaction
    // still completes, and its known result must survive the reader failure.
    view.invalidate(Error::new(ErrorCode::Closed, "test lost read lease"));
    assert_eq!(tx.commit().unwrap_err().code, ErrorCode::CommittedFailure);
    assert!(!client.is_fenced());
    assert!(view.check().is_err());
    assert!(view.successor_state().is_err());
    let mut next = client.begin(fixture.store.clone(), &mut worker).unwrap();
    assert_eq!(next.get(&target, b"a").unwrap().unwrap(), b"committed");
    next.commit().unwrap();
    drop(worker);
    drop(view);
    drop(client);
    fixture.cleanup();
}

#[test]
fn confirmed_commit_keeps_old_rows_and_pins_after_the_transaction_lane_is_reused() {
    let fixture = Fixture::new();
    let lease = fixture.open(71);
    let view = fixture.export(lease);
    assert_eq!(fixture.view(view, get()).unwrap_err().code, ErrorCode::Busy);
    fixture.view(view, ReadViewAction::Renew).unwrap();
    fixture.op(lease, 4, stage());
    let cut = fixture.store.epochs.cut().unwrap();
    fixture.complete(71, lease, Outcome::Commit, || {
        assert_eq!(
            fixture.view(view, get()).unwrap_err().code,
            ErrorCode::Busy,
            "a saved decision alone does not complete physical cleanup"
        );
    });
    assert!(!fixture.store.epochs.drained(cut).unwrap());
    let next = fixture.open(72);
    fixture.op(next, 1, stage());
    let ReadViewValue::Point { value, .. } = fixture.view(view, get()).unwrap() else {
        panic!("point")
    };
    assert_eq!(value.as_deref(), Some(b"old-a".as_slice()));
    let ReadViewValue::Rows(rows) = fixture
        .view(
            view,
            ReadViewAction::Scan {
                access: access(),
                lower: Bound::Included(b"a".to_vec()),
                upper: Bound::Included(b"b".to_vec()),
                reverse: true,
                limit: 2,
            },
        )
        .unwrap()
    else {
        panic!("scan")
    };
    assert_eq!(
        rows.into_iter()
            .map(|row| (row.key, row.value))
            .collect::<Vec<_>>(),
        vec![
            (b"b".to_vec(), b"old-b".to_vec()),
            (b"a".to_vec(), b"old-a".to_vec())
        ]
    );
    fixture.view(view, ReadViewAction::Close).unwrap();
    assert!(fixture.store.epochs.drained(cut).unwrap());
    assert!(fixture.view(view, get()).is_err());
    fixture.op(next, 2, Action::Abort);
    fixture.cleanup();
}

#[test]
fn pending_heartbeat_renews_original_view_and_idle_expiry_releases_its_pin() {
    let fixture = Fixture::new();
    let lease = fixture.open(81);
    let view = fixture.export(lease);
    fixture.elapse(20_000);
    fixture.op(lease, 4, Action::Heartbeat { owner: 0 });
    fixture.elapse(20_000);
    fixture.op(lease, 5, Action::Abort);
    fixture.view(view, get()).unwrap();
    let cut = fixture.store.epochs.cut().unwrap();
    assert!(!fixture.store.epochs.drained(cut).unwrap());
    fixture.elapse(11_000);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture.store.epochs.drained(cut).unwrap() {
        assert!(
            Instant::now() < deadline,
            "idle shard service did not reclaim the expired reader"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(fixture.view(view, ReadViewAction::Renew).is_err());
    assert!(fixture.view(view, get()).is_err());
    fixture.view(view, ReadViewAction::Close).unwrap();
    fixture.cleanup();
}

#[test]
fn fenced_views_refuse_reads_but_exact_close_can_release_ownership() {
    let fixture = Fixture::new();
    let lease = fixture.open(91);
    let view = fixture.export(lease);
    fixture.op(lease, 4, Action::Abort);
    let cut = fixture.store.epochs.cut().unwrap();
    fixture
        .store
        .fence(Error::new(ErrorCode::Fatal, "injected owner failure"));
    assert!(fixture.view(view, get()).is_err());
    assert!(fixture.view(view, ReadViewAction::Renew).is_err());
    assert!(fixture
        .view(
            Id {
                incarnation: view.incarnation ^ 1,
                ..view
            },
            ReadViewAction::Close
        )
        .is_err());
    assert!(!fixture.store.epochs.drained(cut).unwrap());
    fixture.view(view, ReadViewAction::Close).unwrap();
    assert!(fixture.store.epochs.drained(cut).unwrap());
    fixture.cleanup();
}

#[test]
fn successor_facts_bind_own_publications_to_the_confirmed_source_outcome() {
    for outcome in [Outcome::Commit, Outcome::Abort] {
        let fixture = Fixture::new();
        let lease = fixture.open(181);
        let view = fixture.export(lease);
        assert_eq!(
            fixture
                .view(view, ReadViewAction::CheckSuccessor)
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        if outcome == Outcome::Abort {
            let origin = Origin {
                transaction: TransactionId {
                    coordinator: 0,
                    worker: 0,
                    incarnation: 181,
                    attempt: 1,
                },
                participant_lease: lease,
                term: 0,
            };
            assert_eq!(
                fixture
                    .store
                    .read_views
                    .complete(view, origin, Outcome::Abort, 1)
                    .unwrap_err()
                    .code,
                ErrorCode::Invalid
            );
            assert_eq!(
                fixture
                    .view(view, ReadViewAction::CheckSuccessor)
                    .unwrap_err()
                    .code,
                ErrorCode::Busy
            );
        }
        fixture.op(
            lease,
            4,
            Action::Stage {
                writes: vec![
                    Write {
                        access: access(),
                        mutation: Mutation::Put,
                        key: b"a".to_vec(),
                        value: b"own-a".to_vec(),
                    },
                    Write {
                        access: access(),
                        mutation: Mutation::Put,
                        key: b"c".to_vec(),
                        value: b"own-c".to_vec(),
                    },
                ],
            },
        );
        fixture.complete(181, lease, outcome, || {
            assert_eq!(
                fixture
                    .view(view, ReadViewAction::CheckSuccessor)
                    .unwrap_err()
                    .code,
                ErrorCode::Busy
            );
        });
        let ReadViewValue::Successor {
            check,
            own_mutations,
        } = fixture.view(view, ReadViewAction::CheckSuccessor).unwrap()
        else {
            panic!("successor facts")
        };
        assert_eq!(
            own_mutations,
            if outcome == Outcome::Commit { 2 } else { 0 }
        );
        assert!(check.is_successor(own_mutations));
        assert_eq!(
            check.current_generation,
            check.captured_generation + own_mutations
        );
        // Foreign writes count separately, even when they restore old values.
        let mut worker = fixture.store.database.worker().unwrap();
        let table = fixture.store.table(access().table).unwrap();
        for value in [b"foreign".as_slice(), b"old-b"] {
            let mut tx = worker.begin().unwrap();
            tx.put(&table.tree, b"b", value).unwrap();
            tx.commit().unwrap();
        }
        drop(worker);
        let ReadViewValue::Successor {
            check: changed,
            own_mutations: still_own,
        } = fixture.view(view, ReadViewAction::CheckSuccessor).unwrap()
        else {
            panic!("successor facts")
        };
        assert_eq!(still_own, own_mutations);
        assert_eq!(changed.current_generation, check.current_generation + 2);
        assert!(!changed.is_successor(still_own));
        let ReadViewValue::Point { value, .. } = fixture.view(view, get()).unwrap() else {
            panic!("old reader")
        };
        assert_eq!(value.as_deref(), Some(b"old-a".as_slice()));
        fixture.view(view, ReadViewAction::Close).unwrap();
        assert!(fixture.view(view, ReadViewAction::CheckSuccessor).is_err());
        fixture.cleanup();
    }
}

#[test]
fn read_only_source_confirms_zero_publications_and_rejects_changed_attestations() {
    let fixture = Fixture::new();
    let lease = fixture.open(191);
    let view = fixture.export(lease);
    fixture.complete(191, lease, Outcome::Commit, || {});
    let origin = Origin {
        transaction: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 191,
            attempt: 1,
        },
        participant_lease: lease,
        term: 0,
    };
    fixture
        .store
        .read_views
        .complete(view, origin, Outcome::Commit, 0)
        .unwrap();
    assert_eq!(
        fixture
            .store
            .read_views
            .complete(view, origin, Outcome::Commit, 1)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let ReadViewValue::Successor {
        check,
        own_mutations,
    } = fixture.view(view, ReadViewAction::CheckSuccessor).unwrap()
    else {
        panic!("successor facts")
    };
    assert_eq!(own_mutations, 0);
    assert!(check.is_successor(own_mutations));
    fixture.view(view, ReadViewAction::Close).unwrap();
    fixture.cleanup();
}

#[test]
fn client_successor_states_preserve_the_original_reader_during_contention_and_staleness() {
    use crate::client::Client;
    use std::collections::BTreeMap;
    use sto_core::protocol::remote::SuccessorState;
    let fixture = Fixture::new();
    let mut client = Client::new(
        fixture.transport.network.clone(),
        BTreeMap::new(),
        stream(),
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut worker = fixture.store.database.worker().unwrap();
    let mut tx = client.begin(fixture.store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    assert_eq!(view.successor_state().unwrap_err().code, ErrorCode::Busy);
    let target = Target {
        owner: 0,
        access: access(),
        log_id: 1,
    };
    tx.mutate(&target, Mutation::Put, b"a", b"own-a").unwrap();
    tx.commit().unwrap();
    assert_eq!(view.successor_state().unwrap(), SuccessorState::Current);
    let mut foreign_worker = fixture.store.database.worker().unwrap();
    let table = fixture.store.table(access().table).unwrap();
    let mut pending = foreign_worker.begin_participant(0).unwrap();
    pending
        .mutate(
            &table.tree,
            table.log_id,
            sto::Mutation::Put,
            b"b",
            b"pending",
            false,
        )
        .unwrap();
    pending.lock().unwrap();
    pending.validate().unwrap();
    assert_eq!(
        view.successor_state().unwrap(),
        SuccessorState::WriterPending
    );
    view.check().unwrap();
    pending.finish(false).unwrap();
    assert_eq!(view.successor_state().unwrap(), SuccessorState::Current);
    let mut foreign = foreign_worker.begin().unwrap();
    foreign.put(&table.tree, b"b", b"foreign").unwrap();
    foreign.commit().unwrap();
    assert_eq!(view.successor_state().unwrap(), SuccessorState::Changed);
    view.check().unwrap();
    assert_eq!(view.outcome().unwrap(), Outcome::Commit);
    view.invalidate(Error::new(
        ErrorCode::Closed,
        "lost original successor authority",
    ));
    assert_eq!(view.successor_state().unwrap_err().code, ErrorCode::Closed);
    drop(view);
    drop(foreign_worker);
    drop(worker);
    drop(client);
    fixture.cleanup();
}
