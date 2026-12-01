use super::*;
use sto_core::protocol::journal::writers::{Writer, Writers};
use sto_core::protocol::write_reservations::{Claim, Scope};

#[test]
fn recovered_catalog_commit_keeps_all_claims_until_physical_completion() {
    recovered_catalogs(Outcome::Commit, false);
}

#[test]
fn recovered_catalog_abort_keeps_all_claims_until_physical_completion() {
    recovered_catalogs(Outcome::Abort, false);
}

#[test]
fn recovered_catalog_commit_replays_rows_under_one_original_decision() {
    recovered_catalogs(Outcome::Commit, true);
}

#[test]
fn recovered_catalog_abort_discards_rows_under_one_original_decision() {
    recovered_catalogs(Outcome::Abort, true);
}

fn recovered_catalogs(outcome: Outcome, populated: bool) {
    let disks = [Disk::new(), Disk::new()];
    let participant = open(&disks[0].0, 0, true);
    let coordinator = open(&disks[1].0, 1, true);
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let service = coordinator.service.clone();
    let mut proxy = RpcServer::start(
        &coordinator.network,
        "127.0.0.1:0",
        move |message, respond| {
            if blocked.load(Ordering::Acquire) {
                respond(Reply::Error(Error::new(
                    ErrorCode::RouteChanged,
                    "injected unavailable coordinator",
                )));
            } else {
                service.dispatch(message, respond);
            }
        },
    )
    .unwrap();
    let transaction = Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 1,
            worker: 7,
            incarnation: 99,
            attempt: 1,
        },
        commit_time: sto_core::clock::distributed::CommitTime::new(
            sto_core::clock::MakoTimestamp::new((1 << 48) + 50, 123, 1).unwrap(),
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![
            Member {
                owner: 0,
                endpoints: vec![participant.endpoint.clone()],
                lease: 70,
            },
            Member {
                owner: 1,
                endpoints: vec![proxy.address().to_owned()],
                lease: 71,
            },
        ],
    };
    coordinator
        .store
        .journal
        .apply(&Record::Begin(transaction.clone()))
        .unwrap();
    let writers = Writers::new(vec![
        Writer::new(claim(Mode::Shared), false, false).unwrap(),
        Writer::new(
            Claim {
                scope: Scope::new(1, b"other/".to_vec()).unwrap(),
                mode: Mode::Reserved,
            },
            true,
            false,
        )
        .unwrap(),
        Writer::new(
            Claim {
                scope: Scope::new(1, b"closed/".to_vec()).unwrap(),
                mode: Mode::Reserved,
            },
            true,
            true,
        )
        .unwrap(),
    ])
    .unwrap();
    let rows: Vec<_> = [b"closed/row".as_slice(), b"other/row"]
        .into_iter()
        .filter(|_| populated)
        .map(|key| sto_core::protocol::redo::Row {
            table: 1,
            key: key.to_vec(),
            value: Some(b"committed".to_vec()),
            commit_time: transaction.commit_time,
        })
        .collect();
    participant
        .store
        .journal
        .apply(&Record::PrepareCatalogs {
            transaction: transaction.clone(),
            rows: rows.clone(),
            writers: writers.clone(),
        })
        .unwrap();
    coordinator
        .store
        .journal
        .apply(&Record::PrepareCatalogs {
            transaction: transaction.clone(),
            rows: vec![],
            writers: writers.clone(),
        })
        .unwrap();
    drop(participant);
    let participant = open(&disks[0].0, 0, false);
    participant.service.recover().unwrap();
    check_catalog_counts(&participant, true);
    if !populated {
        // Prepared row writes also block certified view capture. Empty intents
        // isolate the prefix-specific writer and exclusion checks below.
        check_catalog_protection(&participant, &writers, true);
    }

    coordinator
        .store
        .journal
        .apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome,
        })
        .unwrap();
    participant
        .store
        .journal
        .apply(&Record::Complete {
            transaction: transaction.clone(),
            outcome,
        })
        .unwrap();
    // Durable completion alone cannot release any catalog's native protection.
    check_catalog_counts(&participant, true);
    if !populated {
        check_catalog_protection(&participant, &writers, true);
    }
    unavailable.store(false, Ordering::Release);
    for _ in 0..2 {
        let Reply::Transaction(reply) =
            participant.call(Message::Transaction(TransactionRequest {
                id: transaction.id,
                lease: 70,
                term: 0,
                action: TransactionAction::Decide {
                    transaction: transaction.clone(),
                    outcome,
                },
            }))
        else {
            panic!("completion reply")
        };
        assert_eq!(reply.result.unwrap(), TransactionValue::Completed(outcome));
    }
    check_catalog_protection(&participant, &writers, false);
    let mut client = participant.client(30, BTreeMap::new());
    let mut worker = participant.store.database.worker().unwrap();
    let mut tx = client
        .begin(participant.store.clone(), &mut worker)
        .unwrap();
    tx.capture_read_view().unwrap();
    for row in &rows {
        assert_eq!(
            tx.get(
                &Target {
                    owner: 0,
                    log_id: 1,
                    access: access()
                },
                &row.key
            )
            .unwrap(),
            if outcome == Outcome::Commit {
                row.value.clone()
            } else {
                None
            }
        );
    }
    assert_eq!(
        tx.get(
            &Target {
                owner: 0,
                log_id: 1,
                access: access()
            },
            b"db/a"
        )
        .unwrap(),
        Some(b"base".to_vec())
    );
    tx.abort().unwrap();
    proxy.shutdown();
}

fn check_catalog_protection(node: &Node, writers: &Writers, held: bool) {
    check_catalog_counts(node, held);
    for (i, writer) in writers.as_slice().iter().enumerate() {
        check_catalog_reader(node, writer, 10 + i as u32, held);
        let mut client = node.client(20 + i as u32, BTreeMap::new());
        let mut worker = node.store.database.worker().unwrap();
        let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        let claim = Claim {
            scope: writer.claim().scope.clone(),
            mode: Mode::Reserved,
        };
        assert_eq!(
            tx.admit_scoped_write(claim).unwrap(),
            if held {
                Admission::WriterBusy
            } else {
                Admission::Admitted
            }
        );
        tx.abort().unwrap();
    }
    let mut client = node.client(29, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_scoped_read_view(Scope::new(1, b"gap/".to_vec()).unwrap())
        .unwrap();
    assert_eq!(
        tx.admit_scoped_write(Claim {
            scope: Scope::new(1, b"gap/".to_vec()).unwrap(),
            mode: Mode::Reserved
        })
        .unwrap(),
        Admission::Admitted
    );
    tx.abort().unwrap();
}

fn check_catalog_reader(node: &Node, writer: &Writer, worker_id: u32, held: bool) {
    let mut client = node.client(worker_id, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    let result = tx.capture_scoped_read_view(writer.claim().scope.clone());
    if held && writer.excludes_readers() {
        assert_eq!(result.unwrap_err().code, ErrorCode::Busy);
    } else {
        result.unwrap();
        tx.abort().unwrap();
    }
}

fn check_catalog_counts(node: &Node, held: bool) {
    let state = node.store.writer_claims.registry.lock();
    assert_eq!(state.writers.len(), if held { 3 } else { 0 });
    assert_eq!(state.readers.gate_count(), if held { 2 } else { 0 });
    assert_eq!(state.connections.gate_count(), usize::from(held));
}

fn open(root: &Path, owner: u32, create: bool) -> Node {
    let engine = std::env::var("MAKO_CATALOG_RECOVERY_ENGINE").unwrap_or_else(|_| "rocksdb".into());
    let expected = match engine.as_str() {
        "rocksdb" => mako_storage_api::EngineKind::RocksDb,
        "masstree" => mako_storage_api::EngineKind::Masstree,
        _ => panic!("unknown catalog recovery engine {engine}"),
    };
    let node = Node::open_with_engine(root, owner, create, engine == "masstree");
    assert_eq!(node.store.database.kind(), expected);
    node
}
