use super::*;
use crate::{
    client::Client,
    log::LocalLog,
    migration::{Kind, Schema, TableAccess, TableSpec},
    receiver::ParticipantService,
    rpc::{Network, RpcServer},
    storage::Store,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use sto_core::protocol::{
    journal::{self, Member, Outcome, Record, Transaction, TransactionId},
    write_reservations::{Admission, Mode},
};

#[path = "writer_promotion_tests.rs"]
mod promotion;
#[path = "commit_failure_tests.rs"]
mod commit_failures;

#[path = "scoped_reader_tests.rs"]
mod readers;

#[path = "durable_exclusion_tests.rs"]
mod exclusion;

#[path = "exclusion_request_tests.rs"]
mod exclusion_requests;
#[path = "connection_request_tests.rs"]
mod connections;
#[path = "catalog_recovery_tests.rs"]
mod catalogs;
#[path = "catalog_reader_tests.rs"]
mod catalog_readers;
#[path = "catalog_writer_tests.rs"]
mod catalog_writers;

struct Disk(PathBuf);
impl Disk {
    fn new() -> Self {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("native writer recovery fixture: {}", path.display());
        Self(path)
    }
}
impl Drop for Disk {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
struct Node {
    store: Arc<Store>,
    log: Arc<LocalLog>,
    network: Arc<Network>,
    service: Arc<ParticipantService>,
    endpoint: String,
}
impl Node {
    fn open(root: &Path, owner: u32, create: bool) -> Self {
        Self::open_with_engine(root, owner, create, false)
    }
    fn open_with_engine(root: &Path, owner: u32, create: bool, masstree: bool) -> Self {
        Self::open_with_table(root, owner, create, masstree, access().table, 1)
    }
    fn open_with_table(
        root: &Path,
        owner: u32,
        create: bool,
        masstree: bool,
        key: TableKey,
        log_id: u16,
    ) -> Self {
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let database = if masstree {
            #[cfg(feature = "masstree-engine")]
            { mako_storage_masstree::database().unwrap() }
            #[cfg(not(feature = "masstree-engine"))]
            { panic!("catalog recovery fixture requires masstree-engine") }
        } else {
            mako_storage_rocksdb::database(root.join("data"), owner as u64, true).unwrap()
        };
        let store = Store::with_engine(
            owner,
            false,
            log.clone(),
            database,
        )
        .unwrap();
        let schema = Schema::new(
            vec![TableSpec {
                access: TableAccess::Sql,
                id: key.table,
                name: "sql".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            }],
            2,
            owner,
        )
        .unwrap();
        {
            let mut worker = store.database.worker().unwrap();
            let table = store.open(&mut worker, key, log_id).unwrap();
            if create {
                let mut seed = worker.begin().unwrap();
                seed.put(&table.tree, b"db/a", b"base").unwrap();
                seed.commit().unwrap();
            }
        }
        log.start_engine(
            raft_host::LocalConfig {
                initial_state: [0; 32],
                group: 77 + u64::from(owner),
                directory: root.join("log"),
                create,
                sync_writes: true,
            },
            &store,
            schema,
            b"distributed writer claims".to_vec(),
        )
        .unwrap();
        let network = Arc::new(Network::default());
        let service = ParticipantService::for_store(&store, network.clone()).unwrap();
        let endpoint = service.endpoint(&store).unwrap();
        Self {
            store,
            log,
            network,
            service,
            endpoint,
        }
    }
    fn call(&self, message: Message) -> Reply {
        self.network
            .call(&self.endpoint, message, Duration::from_secs(5))
            .unwrap()
    }
    fn open_actor(&self, stream: Stream, nonce: u64) -> u64 {
        let Reply::OpenStream(Ok(lease)) = self.call(Message::OpenStream { stream, nonce }) else {
            panic!("open actor")
        };
        lease
    }
    fn op(&self, stream: Stream, lease: u64, sequence: u64, action: Action) -> Result<Value> {
        let Reply::Participant(reply) = self.call(Message::Participant(Request {
            stream,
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
        reply.result
    }
    fn client(&self, worker: u32, peers: BTreeMap<u32, String>) -> Client {
        Client::new(
            self.network.clone(),
            peers,
            Stream {
                node: self.store.owner,
                worker,
            },
            0,
            Duration::from_secs(5),
        )
        .unwrap()
    }
}
impl Drop for Node {
    fn drop(&mut self) {
        self.store.shutdown();
        self.log.shutdown();
    }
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
fn claim(mode: Mode) -> Claim {
    Claim {
        scope: sto_core::protocol::write_reservations::Scope::new(1, b"db/".to_vec()).unwrap(),
        mode,
    }
}

fn partial_admission(capacity: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    if capacity {
        nodes[1].store.writer_claims.registry.lock().writers =
            Registry::new(1, crate::receiver::fresh_lease().unwrap(), 1).unwrap();
    }
    // Model another coordinator still acquiring its all-owner claim set.
    let stream = Stream { node: 1, worker: 7 };
    let lease = nodes[1].open_actor(stream, 71);
    nodes[1]
        .op(stream, lease, 1, Action::CaptureReadView { owner: 1 })
        .unwrap();
    let mut blocking = claim(Mode::Shared);
    if capacity {
        blocking.scope =
            sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap();
    }
    assert!(matches!(
        nodes[1]
            .op(
                stream,
                lease,
                2,
                Action::AcquireWriter {
                    owner: 1,
                    claim: blocking
                }
            )
            .unwrap(),
        Value::WriterClaim(Acquisition::Granted(_))
    ));
    let mut client = nodes[0].client(0, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        if capacity {
            Admission::Capacity
        } else {
            Admission::WriterBusy
        }
    );
    assert_eq!(
        nodes[0].store.writer_claims.registry.lock().writers.len(),
        0
    );
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    for owner in 0..2 {
        assert_eq!(
            tx.get(
                &Target {
                    owner,
                    log_id: 1,
                    access: access()
                },
                b"db/a"
            )
            .unwrap(),
            Some(b"base".to_vec())
        );
    }
    nodes[1].op(stream, lease, 3, Action::Abort).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    let id = tx.id();
    tx.commit().unwrap();
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        let entry = node.store.journal.lookup(id).unwrap().unwrap();
        assert_eq!(
            entry.participant.as_ref().unwrap().writer,
            Some(claim(Mode::Reserved))
        );
    }
}

#[test]
fn remote_contention_retracts_partial_admission_and_preserves_both_readers() {
    partial_admission(false);
}
#[test]
fn remote_capacity_retracts_partial_admission_and_preserves_both_readers() {
    partial_admission(true);
}

#[test]
fn pending_physical_writer_is_retryable_without_replacing_the_old_reader() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    let id = tx.id();
    let target = Target {
        owner: 0,
        log_id: 1,
        access: access(),
    };
    let mut foreign_worker = node.store.database.worker().unwrap();
    let table = node.store.table(access().table).unwrap();
    let mut pending = foreign_worker.begin_participant(0).unwrap();
    pending
        .mutate(
            &table.tree,
            table.log_id,
            mako_storage_api::Mutation::Put,
            b"db/a",
            b"pending",
            false,
        )
        .unwrap();
    pending.lock().unwrap();
    pending.validate().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::WriterBusy
    );
    assert_eq!(tx.get(&target, b"db/a").unwrap(), Some(b"base".to_vec()));
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    pending.finish(false).unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    assert_eq!(tx.id(), id);
    tx.abort().unwrap();
}

#[test]
fn a_writer_starting_during_acquisition_retracts_every_claim_before_retry() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let (hold, held) = mpsc::sync_channel(1);
    let first = Arc::new(AtomicBool::new(true));
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let pause = matches!(&message, Message::Participant(r) if matches!(r.action, Action::AcquireWriter { .. }))
            && first.swap(false, Ordering::AcqRel);
        let hold = hold.clone();
        service.dispatch(message, Box::new(move |reply| {
            if pause { hold.try_send((reply, respond)).unwrap_or_else(|_| panic!("claim hold occupied")); }
            else { respond(reply); }
        }));
    }).unwrap();
    let store = nodes[0].store.clone();
    let network = nodes[0].network.clone();
    let endpoint = proxy.address().to_owned();
    let (reported, report) = mpsc::sync_channel(1);
    let (retry, resume) = mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        let mut client = Client::new(
            network,
            BTreeMap::from([(1, endpoint)]),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(10),
        )
        .unwrap();
        let mut worker = store.database.worker().unwrap();
        let mut tx = client.begin(store, &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        let id = tx.id();
        let refused = tx.admit_scoped_write(claim(Mode::Reserved)).unwrap();
        for owner in 0..2 {
            assert_eq!(
                tx.get(
                    &Target {
                        owner,
                        log_id: 1,
                        access: access()
                    },
                    b"db/a"
                )
                .unwrap(),
                Some(b"base".to_vec())
            );
        }
        reported.send(refused).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        assert_eq!(tx.id(), id);
        tx.abort().unwrap();
    });
    let (reply, respond) = held.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(&reply, Reply::Participant(r) if matches!(r.result, Ok(Value::WriterClaim(Acquisition::Granted(_)))))
    );
    let mut foreign_worker = nodes[0].store.database.worker().unwrap();
    let table = nodes[0].store.table(access().table).unwrap();
    let mut pending = foreign_worker.begin_participant(0).unwrap();
    pending
        .mutate(
            &table.tree,
            table.log_id,
            mako_storage_api::Mutation::Put,
            b"db/a",
            b"pending",
            false,
        )
        .unwrap();
    pending.lock().unwrap();
    pending.validate().unwrap();
    respond(reply);
    assert_eq!(
        report.recv_timeout(Duration::from_secs(10)).unwrap(),
        Admission::WriterBusy
    );
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    pending.finish(false).unwrap();
    retry.send(()).unwrap();
    thread.join().unwrap();
    proxy.shutdown();
}

#[test]
fn lost_partial_cancellation_reply_requires_abort_and_keeps_the_original_identity() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let stream = Stream { node: 1, worker: 7 };
    let lease = nodes[1].open_actor(stream, 71);
    nodes[1]
        .op(stream, lease, 1, Action::CaptureReadView { owner: 1 })
        .unwrap();
    nodes[1]
        .op(
            stream,
            lease,
            2,
            Action::AcquireWriter {
                owner: 1,
                claim: claim(Mode::Reserved),
            },
        )
        .unwrap();
    let once = Arc::new(AtomicBool::new(true));
    let service = nodes[0].service.clone();
    let mut proxy = RpcServer::start(&nodes[0].network, "127.0.0.1:0", move |message, respond| {
        let lose = matches!(&message, Message::Participant(r) if matches!(r.action, Action::CancelWriter { .. }))
            && once.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            respond(if lose { Reply::Error(Error::new(ErrorCode::Transport, "lost cancellation reply")) } else { reply });
        }));
    }).unwrap();
    let mut client = nodes[1].client(0, BTreeMap::from([(0, proxy.address().to_owned())]));
    let mut worker = nodes[1].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[1].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    let id = tx.id();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Shared)).unwrap_err().code,
        ErrorCode::Transport
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.heartbeat().unwrap_err().code, ErrorCode::Transport);
    assert!(nodes[0]
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    tx.abort().unwrap();
    nodes[1].op(stream, lease, 3, Action::Abort).unwrap();
    let mut next = client.begin(nodes[1].store.clone(), &mut worker).unwrap();
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn a_final_check_reply_cannot_admit_a_reservation_after_its_participants_expire() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let acquired = Arc::new(AtomicBool::new(false));
    let (hold, held) = mpsc::sync_channel(1);
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        if matches!(&message, Message::Participant(r) if matches!(r.action, Action::AcquireWriter { .. })) {
            acquired.store(true, Ordering::Release);
        }
        let pause = matches!(&message, Message::Participant(r) if matches!(r.action, Action::CheckReadView { .. }))
            && acquired.swap(false, Ordering::AcqRel);
        let hold = hold.clone();
        service.dispatch(message, Box::new(move |reply| {
            if pause { hold.try_send((reply, respond)).unwrap_or_else(|_| panic!("final check hold occupied")); }
            else { respond(reply); }
        }));
    }).unwrap();
    let network = nodes[0].network.clone();
    let store = nodes[0].store.clone();
    let endpoint = proxy.address().to_owned();
    let (finished, result) = mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        let mut client = Client::new(
            network,
            BTreeMap::from([(1, endpoint)]),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(60),
        )
        .unwrap();
        let mut worker = store.database.worker().unwrap();
        let mut tx = client.begin(store, &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        let admission = tx.admit_scoped_write(claim(Mode::Reserved));
        if admission.is_err() {
            assert_eq!(
                tx.get(
                    &Target {
                        owner: 0,
                        log_id: 1,
                        access: access()
                    },
                    b"db/a"
                )
                .unwrap_err()
                .code,
                ErrorCode::Transport,
                "late admission must poison the original attempt"
            );
        }
        finished.send((admission, tx.abort())).unwrap();
    });
    let (reply, respond) = held.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(&reply, Reply::Participant(r) if matches!(r.result, Ok(Value::ReadView(check)) if check.is_current()))
    );
    // Hold an already successful final response while both affine owners reach
    // their real idle expiry. Returning this old reply cannot revive the claim.
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while nodes
        .iter()
        .any(|n| !n.store.writer_claims.registry.lock().writers.is_empty())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "participants did not expire"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut client = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut other = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    other.capture_read_view().unwrap();
    assert_eq!(
        other.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    respond(reply);
    let (admission, cleanup) = result.recv_timeout(Duration::from_secs(10)).unwrap();
    thread.join().unwrap();
    assert_eq!(admission.unwrap_err().code, ErrorCode::Transport);
    cleanup.unwrap();
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
    }
    other.abort().unwrap();
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    proxy.shutdown();
}

#[test]
fn drop_and_fenced_shutdown_release_active_claims_only_after_aborting_private_writes() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let target = Target {
        owner: 0,
        log_id: 1,
        access: access(),
    };
    for lose_authority in [false, true] {
        let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        tx.mutate(&target, Mutation::Put, b"db/a", b"private")
            .unwrap();
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
        if lose_authority {
            node.store
                .fence(Error::new(ErrorCode::Fatal, "injected authority failure"));
            assert!(tx.heartbeat().is_err());
        }
        drop(tx);
        if lose_authority {
            // Foreground cleanup cannot use a fenced service. The affine
            // participant still owns its claim until shutdown confirms abort.
            assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
            node.store.shutdown();
            assert!(node.store.writer_claims.registry.lock().writers.is_empty());
            let table = node.store.table(access().table).unwrap();
            let mut check = worker.begin().unwrap();
            assert_eq!(
                check.get(&table.tree, b"db/a").unwrap(),
                Some(b"base".to_vec())
            );
            check.abort().unwrap();
            continue;
        }
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
        let mut next = client.begin(node.store.clone(), &mut worker).unwrap();
        next.capture_read_view().unwrap();
        assert_eq!(next.get(&target, b"db/a").unwrap(), Some(b"base".to_vec()));
        assert_eq!(
            next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        next.abort().unwrap();
    }
}

#[test]
fn restored_empty_claim_blocks_writers_until_confirmed_physical_completion() {
    restored_empty_ownership(false, Outcome::Abort);
}

#[test]
fn restored_exclusion_blocks_readers_until_confirmed_abort() {
    restored_empty_ownership(true, Outcome::Abort);
}

#[test]
fn restored_exclusion_blocks_readers_until_confirmed_commit() {
    restored_empty_ownership(true, Outcome::Commit);
}

fn restored_empty_ownership(exclusive: bool, outcome: Outcome) {
    restored_connection_ownership(exclusive, false, outcome);
}
#[test]
fn restored_connection_exclusion_waits_for_physical_abort() {
    restored_connection_ownership(true, true, Outcome::Abort);
}
#[test]
fn restored_connection_exclusion_waits_for_physical_commit() {
    restored_connection_ownership(true, true, Outcome::Commit);
}
fn restored_connection_ownership(exclusive: bool, connections: bool, outcome: Outcome) {
    let disks = [Disk::new(), Disk::new()];
    let participant = Node::open(&disks[0].0, 0, true);
    let coordinator = Node::open(&disks[1].0, 1, true);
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
    let prepared = if connections {
        Record::PrepareConnectionExclusive {
            transaction: transaction.clone(), rows: vec![], writer: claim(Mode::Reserved),
        }
    } else if exclusive {
        Record::PrepareExclusive {
            transaction: transaction.clone(),
            rows: vec![],
            writer: claim(Mode::Reserved),
        }
    } else {
        Record::PrepareWriter {
            transaction: transaction.clone(),
            rows: vec![],
            writer: claim(Mode::Reserved),
        }
    };
    for node in [&participant, &coordinator] {
        node.store.journal.apply(&prepared).unwrap();
    }
    drop(participant);
    let participant = Node::open(&disks[0].0, 0, false);
    let check_reader = |blocked: bool| {
        let mut client = participant.client(8, BTreeMap::new());
        let mut worker = participant.store.database.worker().unwrap();
        let mut tx = client
            .begin(participant.store.clone(), &mut worker)
            .unwrap();
        let result = tx.capture_scoped_read_view(claim(Mode::Shared).scope);
        if blocked {
            assert_eq!(result.unwrap_err().code, ErrorCode::Busy);
        } else {
            result.unwrap();
            tx.abort().unwrap();
        }
    };
    check_reader(exclusive);
    assert_eq!(participant.store.writer_claims.registry.lock().connections.gate_count(), usize::from(connections));
    let mut client = participant.client(0, BTreeMap::new());
    let mut worker = participant.store.database.worker().unwrap();
    let mut tx = client
        .begin(participant.store.clone(), &mut worker)
        .unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::WriterBusy
    );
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
    assert_eq!(
        participant
            .store
            .writer_claims
            .registry
            .lock()
            .writers
            .len(),
        1
    );
    // Saving completion is not the affine participant's physical acknowledgement.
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
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::WriterBusy
    );
    check_reader(exclusive);
    assert_eq!(participant.store.writer_claims.registry.lock().connections.gate_count(), usize::from(connections));
    unavailable.store(false, Ordering::Release);
    let Reply::Transaction(reply) = participant.call(Message::Transaction(TransactionRequest {
        id: transaction.id,
        lease: 70,
        term: 0,
        action: TransactionAction::Decide {
            transaction,
            outcome,
        },
    })) else {
        panic!("completion reply")
    };
    assert_eq!(reply.result.unwrap(), TransactionValue::Completed(outcome));
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    tx.abort().unwrap();
    assert!(participant
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    assert_eq!(
        participant
            .store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        0
    );
    check_reader(false);
    assert_eq!(participant.store.writer_claims.registry.lock().connections.gate_count(), 0);
    proxy.shutdown();
}

#[test]
fn lost_prepare_and_unavailable_abort_keep_the_claim_until_original_resolution() {
    lost_prepare_claim(false);
}

fn lost_prepare_claim(promote: bool) {
    lost_prepare_claim_with_exclusion(promote, false);
}

fn lost_prepare_claim_with_exclusion(promote: bool, exclusive: bool) {
    lost_prepare_claim_with_connections(promote, exclusive, false);
}
#[test]
fn lost_prepare_retains_both_exclusion_domains_until_original_resolution() {
    lost_prepare_claim_with_connections(true, true, true);
}
fn lost_prepare_claim_with_connections(promote: bool, exclusive: bool, connections: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let unavailable = Arc::new(AtomicBool::new(true));
    let blocked = unavailable.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        if matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Abort, .. }))
            && blocked.load(Ordering::Acquire)
        {
            respond(Reply::Error(Error::new(ErrorCode::Transport, "abort participant unavailable")));
            return;
        }
        let lose = matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Prepare { .. }));
        service.dispatch(message, Box::new(move |reply| {
            respond(if lose { Reply::Error(Error::new(ErrorCode::Transport, "lost prepare reply")) } else { reply });
        }));
    }).unwrap();
    let mut source = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = source.begin(nodes[0].store.clone(), &mut worker).unwrap();
    if exclusive {
        tx.capture_scoped_read_view(claim(Mode::Reserved).scope)
            .unwrap();
    } else {
        tx.capture_read_view().unwrap();
    }
    assert_eq!(
        tx.admit_scoped_write(claim(if promote {
            Mode::Shared
        } else {
            Mode::Reserved
        }))
        .unwrap(),
        Admission::Admitted
    );
    if promote {
        tx.mutate(
            &Target {
                owner: 1,
                log_id: 1,
                access: access(),
            },
            Mutation::Put,
            b"db/promoted",
            b"original",
        )
        .unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
    }
    if exclusive {
        assert_eq!(
            if connections { tx.exclude_connections().unwrap() } else { tx.exclude_readers().unwrap() },
            sto_core::protocol::reader_exclusion::Admission::Granted
        );
    }
    let id = tx.id();
    assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Unknown);
    assert!(source.is_fenced());
    assert!(nodes[0]
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    assert_eq!(
        nodes[0].store.journal.lookup(id).unwrap().unwrap().decision,
        Some(Outcome::Abort)
    );
    let entry = nodes[1].store.journal.lookup(id).unwrap().unwrap();
    assert!(entry.unresolved());
    assert_eq!(
        entry.participant.as_ref().unwrap().reader_exclusion,
        exclusive
    );
    assert_eq!(
        nodes[1]
            .store
            .writer_claims
            .registry
            .lock()
            .readers
            .gate_count(),
        usize::from(exclusive)
    );
    assert_eq!(
        entry.participant.as_ref().unwrap().writer,
        Some(claim(Mode::Reserved))
    );
    assert_eq!(entry.participant.as_ref().unwrap().connection_exclusion, connections);
    assert_eq!(nodes[1].store.writer_claims.registry.lock().connections.gate_count(), usize::from(connections));
    let mut other = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut next = other.begin(nodes[0].store.clone(), &mut worker).unwrap();
    if promote || exclusive {
        // Prepared row locks also exclude creation of a newer snapshot.
        let capture = if exclusive {
            next.capture_scoped_read_view(claim(Mode::Reserved).scope)
        } else {
            next.capture_read_view()
        };
        assert_eq!(capture.unwrap_err().code, ErrorCode::Busy);
        next.abort().unwrap();
        unavailable.store(false, Ordering::Release);
        assert_eq!(
            crate::client::resolve_transaction(
                nodes[0].network.clone(),
                nodes[0].store.clone(),
                id,
                Duration::from_secs(5)
            )
            .unwrap(),
            Outcome::Abort
        );
        for node in &nodes {
            assert_eq!(node.store.writer_claims.registry.lock().connections.gate_count(), 0);
            assert!(node.store.writer_claims.registry.lock().writers.is_empty());
            assert_eq!(
                node.store
                    .writer_claims
                    .registry
                    .lock()
                    .readers
                    .gate_count(),
                0
            );
        }
        let mut next = other.begin(nodes[0].store.clone(), &mut worker).unwrap();
        next.capture_read_view().unwrap();
        assert_eq!(
            next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        assert_eq!(
            next.get(
                &Target {
                    owner: 1,
                    log_id: 1,
                    access: access()
                },
                b"db/promoted"
            )
            .unwrap(),
            None
        );
        next.abort().unwrap();
        proxy.shutdown();
        return;
    }
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::WriterBusy
    );
    unavailable.store(false, Ordering::Release);
    assert_eq!(
        crate::client::resolve_transaction(
            nodes[0].network.clone(),
            nodes[0].store.clone(),
            id,
            Duration::from_secs(5)
        )
        .unwrap(),
        Outcome::Abort
    );
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    assert!(source.is_fenced());
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn abandoned_active_claim_expires_by_aborting_the_participant_and_fencing_old_requests() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let stream = Stream { node: 0, worker: 7 };
    let lease = node.open_actor(stream, 71);
    node.op(stream, lease, 1, Action::CaptureReadView { owner: 0 })
        .unwrap();
    node.op(
        stream,
        lease,
        2,
        Action::AcquireWriter {
            owner: 0,
            claim: claim(Mode::Reserved),
        },
    )
    .unwrap();
    node.op(
        stream,
        lease,
        3,
        Action::Stage {
            writes: vec![Write {
                access: access(),
                mutation: Mutation::Put,
                key: b"db/a".to_vec(),
                value: b"abandoned".to_vec(),
            }],
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while !node.store.writer_claims.registry.lock().writers.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "idle claim was not reclaimed"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(node
        .op(stream, lease, 4, Action::Heartbeat { owner: 0 })
        .is_err());
    let mut client = node.client(0, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut tx = client.begin(node.store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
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
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    tx.abort().unwrap();
}

#[test]
fn lost_acquisition_reply_poisoned_attempt_aborts_every_original_claim() {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let once = Arc::new(AtomicBool::new(true));
    let lost = once.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let drop_reply = matches!(&message, Message::Participant(r) if matches!(r.action, Action::AcquireWriter { .. }))
            && lost.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            respond(if drop_reply { Reply::Error(Error::new(ErrorCode::Transport, "lost acquired claim reply")) } else { reply });
        }));
    }).unwrap();
    let mut client = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved))
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert_eq!(
        tx.get(
            &Target {
                owner: 0,
                log_id: 1,
                access: access()
            },
            b"db/a"
        )
        .unwrap_err()
        .code,
        ErrorCode::Transport
    );
    for node in &nodes {
        assert_eq!(node.store.writer_claims.registry.lock().writers.len(), 1);
    }
    tx.abort().unwrap();
    for node in &nodes {
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    let mut next = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn partially_completed_empty_reservation_still_blocks_distributed_admission() {
    use std::sync::mpsc;
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let (hold, held) = mpsc::sync_channel(1);
    let first = Arc::new(AtomicBool::new(true));
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        if matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Commit, .. }))
            && first.swap(false, Ordering::AcqRel)
        {
            // Return to the reactor while the parent retains this request.
            hold.try_send((message, respond)).unwrap_or_else(|_| panic!("completion hold occupied"));
        } else { service.dispatch(message, respond); }
    }).unwrap();
    let store = nodes[0].store.clone();
    let network = nodes[0].network.clone();
    let endpoint = proxy.address().to_owned();
    let (finished, result) = mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        let mut client = Client::new(
            network,
            BTreeMap::from([(1, endpoint)]),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(10),
        )
        .unwrap();
        let mut worker = store.database.worker().unwrap();
        let mut tx = client.begin(store, &mut worker).unwrap();
        tx.capture_read_view().unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
        finished.send(tx.commit()).unwrap();
    });
    let (message, respond) = held
        .recv_timeout(Duration::from_secs(10))
        .expect("remote completion did not reach hold");
    assert!(nodes[0]
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    assert_eq!(
        nodes[1].store.writer_claims.registry.lock().writers.len(),
        1
    );
    let mut client = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut next = client.begin(nodes[0].store.clone(), &mut worker).unwrap();
    next.capture_read_view().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Shared)).unwrap(),
        Admission::WriterBusy
    );
    assert!(nodes[0]
        .store
        .writer_claims
        .registry
        .lock()
        .writers
        .is_empty());
    nodes[1].service.dispatch(message, respond);
    result
        .recv_timeout(Duration::from_secs(10))
        .expect("completion did not finish")
        .unwrap();
    thread.join().unwrap();
    assert_eq!(
        next.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    next.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn unknown_reserved_commit_keeps_original_identity_and_resolution_never_replays_rows() {
    unknown_reserved_claim(false);
}

fn unknown_reserved_claim(promote: bool) {
    let disks = [Disk::new(), Disk::new()];
    let nodes = [
        Node::open(&disks[0].0, 0, true),
        Node::open(&disks[1].0, 1, true),
    ];
    let once = Arc::new(AtomicBool::new(true));
    let lost = once.clone();
    let service = nodes[1].service.clone();
    let mut proxy = RpcServer::start(&nodes[1].network, "127.0.0.1:0", move |message, respond| {
        let drop_reply = matches!(&message, Message::Transaction(r) if matches!(r.action, TransactionAction::Decide { outcome: Outcome::Commit, .. }))
            && lost.swap(false, Ordering::AcqRel);
        service.dispatch(message, Box::new(move |reply| {
            respond(if drop_reply { Reply::Error(Error::new(ErrorCode::Transport, "lost committed claim reply")) } else { reply });
        }));
    }).unwrap();
    let mut source = nodes[0].client(0, BTreeMap::from([(1, proxy.address().to_owned())]));
    let mut worker = nodes[0].store.database.worker().unwrap();
    let mut tx = source.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(if promote {
            Mode::Shared
        } else {
            Mode::Reserved
        }))
        .unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        tx.mutate(
            &Target {
                owner,
                log_id: 1,
                access: access(),
            },
            Mutation::Put,
            b"db/written",
            b"saved",
        )
        .unwrap();
    }
    if promote {
        tx.mutate(
            &Target {
                owner: 1,
                log_id: 1,
                access: access(),
            },
            Mutation::Put,
            b"db/promoted",
            b"original",
        )
        .unwrap();
        assert_eq!(
            tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
            Admission::Admitted
        );
    }
    let id = tx.id();
    assert_eq!(tx.commit().unwrap_err().code, ErrorCode::Unknown);
    assert!(source.is_fenced());
    for node in &nodes {
        let p = node
            .store
            .journal
            .lookup(id)
            .unwrap()
            .unwrap()
            .participant
            .unwrap();
        assert_eq!(p.outcome, Some(Outcome::Commit));
        assert_eq!(p.writer, Some(claim(Mode::Reserved)));
        assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    }
    let mut later = nodes[0].client(1, BTreeMap::from([(1, nodes[1].endpoint.clone())]));
    let mut tx = later.begin(nodes[0].store.clone(), &mut worker).unwrap();
    tx.capture_read_view().unwrap();
    assert_eq!(
        tx.admit_scoped_write(claim(Mode::Reserved)).unwrap(),
        Admission::Admitted
    );
    for owner in 0..2 {
        let target = Target {
            owner,
            log_id: 1,
            access: access(),
        };
        assert_eq!(
            tx.get(&target, b"db/written").unwrap(),
            Some(b"saved".to_vec())
        );
        tx.mutate(&target, Mutation::Put, b"db/written", b"later")
            .unwrap();
    }
    tx.commit().unwrap();
    for _ in 0..2 {
        assert_eq!(
            crate::client::resolve_transaction(
                nodes[0].network.clone(),
                nodes[0].store.clone(),
                id,
                Duration::from_secs(5)
            )
            .unwrap(),
            Outcome::Commit
        );
    }
    let mut check = later.begin(nodes[0].store.clone(), &mut worker).unwrap();
    for owner in 0..2 {
        assert_eq!(
            check
                .get(
                    &Target {
                        owner,
                        log_id: 1,
                        access: access()
                    },
                    b"db/written"
                )
                .unwrap(),
            Some(b"later".to_vec())
        );
    }
    check.abort().unwrap();
    proxy.shutdown();
}

#[test]
fn a_zero_byte_staged_mutation_cannot_cancel_its_claim_as_effect_free() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    let stream = Stream { node: 0, worker: 0 };
    let lease = node.open_actor(stream, 91);
    node.op(stream, lease, 1, Action::CaptureReadView { owner: 0 })
        .unwrap();
    let claim = Claim {
        scope: sto_core::protocol::write_reservations::Scope::new(1, vec![]).unwrap(),
        mode: Mode::Reserved,
    };
    let Value::WriterClaim(Acquisition::Granted(id)) = node
        .op(stream, lease, 2, Action::AcquireWriter { owner: 0, claim })
        .unwrap()
    else {
        panic!("claim")
    };
    node.op(
        stream,
        lease,
        3,
        Action::Stage {
            writes: vec![Write {
                access: access(),
                mutation: Mutation::Put,
                key: vec![],
                value: vec![],
            }],
        },
    )
    .unwrap();
    assert_eq!(
        node.op(stream, lease, 4, Action::CancelWriter { id })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    // The failed illegal operation aborts the whole native attempt before its
    // claim is released. An empty key/value must still count as a private write.
    assert!(node.store.writer_claims.registry.lock().writers.is_empty());
    let mut client = node.client(1, BTreeMap::new());
    let mut worker = node.store.database.worker().unwrap();
    let mut check = client.begin(node.store.clone(), &mut worker).unwrap();
    assert_eq!(
        check
            .get(
                &Target {
                    owner: 0,
                    log_id: 1,
                    access: access()
                },
                b""
            )
            .unwrap(),
        None
    );
    check.abort().unwrap();
}
