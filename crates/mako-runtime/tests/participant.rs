#![cfg(feature = "native-storage")]
#[path = "support/test_store.rs"]
mod test_store;
use test_store::TestStore;

use mako_runtime::{
    receiver::RunningShard,
    rpc::Network,
    storage::{CommitLog, Store},
    wire::*,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::protocol::journal::{
    self, Entry, Journal, Member, MemoryLog, Outcome, Record, Transaction, TransactionId,
};

fn access() -> Access {
    Access {
        table: TableKey {
            table: 1,
            warehouse: 0,
        },
        route: None,
    }
}
fn provision(store: Arc<Store>) -> TestStore {
    let mut worker = store.database.worker().unwrap();
    store.open(&mut worker, access().table, 1).unwrap();
    TestStore(store)
}
struct Peer {
    network: Arc<Network>,
    endpoint: String,
    lease: u64,
}
impl Peer {
    fn new(network: Arc<Network>, endpoint: &str) -> Self {
        let reply = network
            .call(
                endpoint,
                Message::OpenStream {
                    stream: Stream { node: 0, worker: 0 },
                    nonce: 42,
                },
                Duration::from_secs(5),
            )
            .unwrap();
        let Reply::OpenStream(Ok(lease)) = reply else {
            panic!("claim reply: {reply:?}");
        };
        Self {
            network,
            endpoint: endpoint.into(),
            lease,
        }
    }
    fn ordinary(&self, attempt: u64, sequence: u64, action: Action) -> Result<Value> {
        self.raw(Request {
            stream: Stream { node: 0, worker: 0 },
            identity: Identity {
                incarnation: self.lease,
                attempt,
                sequence,
                term: 0,
            },
            action,
        })
    }
    fn raw(&self, request: Request) -> Result<Value> {
        match self.network.call(
            &self.endpoint,
            Message::Participant(request),
            Duration::from_secs(5),
        )? {
            Reply::Participant(response) => response.result,
            Reply::Error(error) => Err(error),
            other => panic!("unexpected reply: {other:?}"),
        }
    }
    fn control(&self, attempt: u64, action: TransactionAction) -> Result<TransactionValue> {
        let id = TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 42,
            attempt,
            token: [0; 2],
        };
        match self.network.call(
            &self.endpoint,
            Message::Transaction(TransactionRequest {
                id,
                lease: self.lease,
                term: 0,
                action,
            }),
            Duration::from_secs(5),
        )? {
            Reply::Transaction(response) => {
                assert_eq!(response.id, id);
                response.result
            }
            Reply::Error(error) => Err(error),
            other => panic!("unexpected control reply: {other:?}"),
        }
    }
    fn lock_only(&self, attempt: u64) -> Transaction {
        let TransactionValue::Locked { timestamp, durable } =
            self.control(attempt, TransactionAction::Lock).unwrap()
        else {
            panic!("lock reply");
        };
        Transaction {
            version: journal::VERSION,
            id: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 42,
                attempt,
                token: [0; 2],
            },
            commit_time: CommitTime::new(timestamp, DistributedTerm::new(0).unwrap()),
            durable,
            members: vec![Member {
                owner: 0,
                endpoints: vec![self.endpoint.clone()],
                lease: self.lease,
            }],
        }
    }
    fn lock(&self, store: &Store, attempt: u64) -> Transaction {
        let transaction = self.lock_only(attempt);
        store
            .journal
            .apply(&Record::Begin(transaction.clone()))
            .unwrap();
        transaction
    }
    fn prepare(&self, store: &Store, attempt: u64) -> Transaction {
        let transaction = self.lock(store, attempt);
        assert_eq!(
            self.control(attempt, TransactionAction::Prepare(transaction.clone()))
                .unwrap(),
            TransactionValue::Prepared
        );
        transaction
    }
    fn decide(
        &self,
        store: &Store,
        transaction: &Transaction,
        outcome: Outcome,
    ) -> Result<TransactionValue> {
        store
            .journal
            .apply(&Record::Decide {
                transaction: transaction.clone(),
                outcome,
            })
            .unwrap();
        self.control(
            transaction.id.attempt,
            TransactionAction::Decide {
                transaction: transaction.clone(),
                outcome,
            },
        )
    }
}
fn write(value: &[u8]) -> Action {
    Action::Stage {
        writes: vec![Write {
            access: access(),
            mutation: Mutation::Put,
            key: b"key".to_vec(),
            value: value.to_vec(),
        }],
    }
}
fn read() -> Action {
    Action::Get {
        access: access(),
        key: b"key".to_vec(),
    }
}

#[test]
fn validate_read_requires_the_locked_unmodified_attempt_and_its_time() {
    let store = Store::new(0, false, Arc::new(MemoryLog::new(0))).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    let validate =
        |tx: Transaction| peer.control(tx.id.attempt, TransactionAction::ValidateRead(tx));
    peer.ordinary(1, 1, write(b"uncommitted")).unwrap();
    let write = peer.lock_only(1);
    assert_eq!(
        validate(write.clone()).unwrap_err().code,
        ErrorCode::Conflict
    );
    peer.ordinary(1, 2, Action::Abort).unwrap();

    assert!(matches!(
        peer.ordinary(2, 1, read()).unwrap(),
        Value::Point { value: None, .. }
    ));
    let tx = peer.lock_only(2);
    let mut wrong_lease = tx.clone();
    wrong_lease.members[0].lease = if peer.lease == 1 { 2 } else { 1 };
    assert_eq!(validate(wrong_lease).unwrap_err().code, ErrorCode::Invalid);
    let mut wrong_mode = tx.clone();
    wrong_mode.durable = !tx.durable;
    assert_eq!(validate(wrong_mode).unwrap_err().code, ErrorCode::Invalid);
    let mut too_early = tx.clone();
    too_early.commit_time = CommitTime::new(
        sto_core::clock::MakoTimestamp::new(1, 0, 1).unwrap(),
        tx.commit_time.term(),
    );
    assert_eq!(validate(too_early).unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(validate(write).unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(
        validate(tx.clone()).unwrap(),
        TransactionValue::ReadValidated
    );
    peer.ordinary(2, 2, Action::Abort).unwrap();
    assert_eq!(validate(tx).unwrap_err().code, ErrorCode::Conflict);
    assert!(store.journal.entries().unwrap().is_empty());
    assert!(store.epochs.drained(store.epochs.cut().unwrap()).unwrap());
}

#[test]
fn prepared_participant_commits_once_and_old_decision_cannot_touch_a_new_attempt() {
    let store = Store::new(0, false, Arc::new(MemoryLog::new(0))).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    peer.ordinary(1, 1, write(b"first")).unwrap();
    let transaction = peer.prepare(&store, 1);
    let decide = TransactionAction::Decide {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    };
    assert_eq!(
        peer.control(1, decide.clone()).unwrap_err().code,
        ErrorCode::Unknown,
        "installation requires a saved decision"
    );
    assert_eq!(
        peer.decide(&store, &transaction, Outcome::Commit).unwrap(),
        TransactionValue::Completed(Outcome::Commit)
    );
    assert_eq!(
        peer.control(1, decide.clone()).unwrap(),
        TransactionValue::Completed(Outcome::Commit)
    );
    assert_eq!(
        peer.ordinary(1, 2, Action::Abort).unwrap_err().code,
        ErrorCode::Unknown
    );
    assert!(
        matches!(peer.ordinary(2, 1, read()).unwrap(), Value::Point { value: Some(v), .. } if v == b"first")
    );
    peer.ordinary(2, 2, write(b"discarded")).unwrap();
    peer.control(1, decide).unwrap(); // Terminal receipt must not release attempt 2.
    assert!(peer.ordinary(3, 1, write(b"stolen")).is_err());
    peer.ordinary(2, 3, Action::Abort).unwrap();
    assert!(
        matches!(peer.ordinary(3, 1, read()).unwrap(), Value::Point { value: Some(v), .. } if v == b"first")
    );
    peer.ordinary(3, 2, Action::Abort).unwrap();
    let cut = store.epochs.cut().unwrap();
    assert!(store.epochs.drained(cut).unwrap());
}

struct FaultJournal {
    inner: MemoryLog,
    fail_completion: AtomicBool,
    panic_completion: bool,
    completions: AtomicUsize,
    term: AtomicU64,
    /// Holds a completion until the journal has listed the entries.
    listing: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    listed: Mutex<Option<mpsc::Sender<()>>>,
}
impl FaultJournal {
    fn new(fail_completion: bool, panic_completion: bool) -> Self {
        Self {
            inner: MemoryLog::new(0),
            fail_completion: AtomicBool::new(fail_completion),
            panic_completion,
            completions: AtomicUsize::new(0),
            term: AtomicU64::new(0),
            listing: Mutex::new(None),
            listed: Mutex::new(None),
        }
    }
}
impl CommitLog for FaultJournal {
    fn replica_status(&self, owner: u32) -> ReplicaStatus {
        ReplicaStatus {
            term: self.term.load(Ordering::Acquire),
            ..self.inner.replica_status(owner)
        }
    }
    fn snapshot_get(
        &self,
        _: u16,
        _: &[u8],
        _: sto_core::clock::MakoTimestamp,
    ) -> Result<Option<Vec<u8>>> {
        Ok(Some(b"historical".to_vec()))
    }
    fn append(&self, _: &[u8], _: CommitTime) -> Result<()> {
        panic!("old row log path");
    }
}
impl Journal for FaultJournal {
    fn durable(&self) -> bool {
        false
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        if matches!(record, Record::Complete { .. }) {
            self.completions.fetch_add(1, Ordering::Relaxed);
            assert!(!self.panic_completion, "injected participant worker panic");
            if self.fail_completion.load(Ordering::Relaxed) {
                return Err(Error::new(ErrorCode::Unknown, "completion reply lost"));
            }
            if let Some((completing, listed)) = self.listing.lock().unwrap().take() {
                completing.send(()).unwrap();
                listed.recv_timeout(Duration::from_secs(10)).unwrap();
            }
        }
        self.inner.apply(record)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        self.inner.lookup(id)
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        let entries = self.inner.entries();
        if let Some(listed) = self.listed.lock().unwrap().take() {
            listed.send(()).unwrap();
        }
        entries
    }
}
#[test]
fn a_worker_may_finish_its_transaction_while_a_new_leader_recovers_it() {
    let log = Arc::new(FaultJournal::new(false, false));
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    peer.ordinary(1, 1, write(b"first")).unwrap();
    let transaction = peer.prepare(&store, 1);

    let (completing, reached) = mpsc::channel();
    let (listed, proceed) = mpsc::channel();
    *log.listing.lock().unwrap() = Some((completing, proceed));
    std::thread::scope(|scope| {
        let decision = scope.spawn(|| peer.decide(&store, &transaction, Outcome::Commit));
        reached.recv_timeout(Duration::from_secs(10)).unwrap();
        // The worker is about to save its completion. The next request sees a
        // new term, and the recovery pass lists the entry as unfinished.
        assert!(log.lookup(transaction.id).unwrap().unwrap().unresolved());
        *log.listed.lock().unwrap() = Some(listed);
        log.term.store(1, Ordering::Release);
        let next = peer.ordinary(2, 1, read()).unwrap();
        assert!(matches!(next, Value::Point { value: Some(v), .. } if v == b"first"));
        assert_eq!(
            decision.join().unwrap().unwrap(),
            TransactionValue::Completed(Outcome::Commit)
        );
    });
    assert!(log.listed.lock().unwrap().is_none(), "recovery did not run");
    assert_eq!(log.completions.load(Ordering::Relaxed), 1);
    // The shard is healthy and the stream continues.
    peer.ordinary(2, 2, write(b"second")).unwrap();
    let transaction = peer.prepare(&store, 2);
    peer.decide(&store, &transaction, Outcome::Commit).unwrap();
    assert!(
        matches!(peer.ordinary(3, 1, read()).unwrap(), Value::Point { value: Some(v), .. } if v == b"second")
    );
    peer.ordinary(3, 2, Action::Abort).unwrap();
}
#[test]
fn prepared_work_survives_listener_teardown_and_recovers_saved_commit_without_abort() {
    let log = Arc::new(FaultJournal::new(true, false));
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let mut peer = Peer::new(network.clone(), server.address());
    peer.ordinary(1, 1, write(b"committed later")).unwrap();
    let transaction = peer.prepare(&store, 1);
    assert_eq!(
        peer.decide(&store, &transaction, Outcome::Commit)
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    let cut = store.epochs.cut().unwrap();
    drop(server);
    assert!(!store.epochs.drained(cut).unwrap());
    assert!(log.lookup(transaction.id).unwrap().unwrap().unresolved());
    let restarted = RunningShard::start(store.clone(), network, &mako_test_ports::address(), 1, 1, 8).unwrap();
    peer.endpoint = restarted.address().into();
    assert!(peer.ordinary(1, 2, Action::Abort).is_err());
    assert!(peer.ordinary(2, 1, write(b"forbidden")).is_err());
    log.fail_completion.store(false, Ordering::Relaxed);
    peer.control(
        1,
        TransactionAction::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Commit,
        },
    )
    .unwrap();
    assert!(store.epochs.drained(cut).unwrap());
    assert!(store
        .journal
        .apply(&Record::Decide {
            transaction,
            outcome: Outcome::Abort
        })
        .is_err());
    assert!(
        matches!(peer.ordinary(2, 1, read()).unwrap(), Value::Point { value: Some(v), .. } if v == b"committed later")
    );
    peer.ordinary(2, 2, Action::Abort).unwrap();
}

#[test]
fn frozen_prepare_rejects_new_writes_terms_and_changed_intent_and_retains_migration_pin() {
    let store = Store::new(0, false, Arc::new(MemoryLog::new(0))).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    peer.ordinary(1, 1, write(b"prepared")).unwrap();
    let transaction = peer.prepare(&store, 1);
    let cut = store.epochs.cut().unwrap();
    assert!(!store.epochs.drained(cut).unwrap());
    assert!(peer.ordinary(1, 2, write(b"late")).is_err());
    assert!(peer
        .raw(Request {
            stream: Stream { node: 0, worker: 0 },
            identity: Identity {
                incarnation: peer.lease,
                attempt: 2,
                sequence: 1,
                term: 1
            },
            action: Action::Abort
        })
        .is_err());
    let mut changed = transaction.clone();
    changed.commit_time = CommitTime::new(
        changed
            .commit_time
            .timestamp()
            .checked_successor(1)
            .unwrap(),
        changed.commit_time.term(),
    );
    assert!(peer
        .control(1, TransactionAction::Prepare(changed))
        .is_err());
    assert!(peer
        .control(1, TransactionAction::Prepare(transaction.clone()))
        .is_ok());
    peer.decide(&store, &transaction, Outcome::Abort).unwrap();
    assert!(store.epochs.drained(cut).unwrap());
    assert!(matches!(
        peer.ordinary(2, 1, read()).unwrap(),
        Value::Point { value: None, .. }
    ));
    peer.ordinary(2, 2, Action::Abort).unwrap();
    assert!(peer
        .control(1, TransactionAction::Prepare(transaction))
        .is_err());
}

#[test]
fn new_attempt_cannot_steal_execution_and_delayed_abort_cannot_cancel_its_successor() {
    let store = Store::new(0, false, Arc::new(MemoryLog::new(0))).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server = RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    peer.ordinary(1, 1, write(b"old")).unwrap();
    assert_eq!(
        peer.ordinary(2, 1, write(b"new")).unwrap_err().code,
        ErrorCode::Conflict
    );
    peer.ordinary(1, 2, Action::Abort).unwrap();
    peer.ordinary(2, 1, write(b"new")).unwrap();
    assert_eq!(
        peer.ordinary(1, 3, Action::Abort).unwrap_err().code,
        ErrorCode::Conflict
    );
    peer.ordinary(2, 2, Action::Abort).unwrap();
}

#[cfg(feature = "replication")]
fn persistent_store(directory: &std::path::Path) -> TestStore {
    use mako_runtime::{
        log::LocalLog,
        migration::{Kind, Schema, TableSpec},
    };
    let schema = Schema::new(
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
    .unwrap();
    let log = LocalLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let log_path = directory.join("log");
    log.start_engine(
        raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 1,
            create: !log_path.exists(),
            directory: log_path,
            sync_writes: true,
        },
        &store,
        schema,
        b"prepared-recovery".to_vec(),
    )
    .unwrap();
    store
}

#[cfg(feature = "replication")]
#[test]
fn durable_native_prepare_restores_commit_abort_and_absent_tombstone_after_restart() {
    for (outcome, tombstone) in [
        (Some(Outcome::Commit), false),
        (Some(Outcome::Commit), true),
        (None, false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = persistent_store(root.path());
        let network = Arc::new(Network::default());
        let server =
            RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
        let mut peer = Peer::new(network.clone(), server.address());
        peer.ordinary(1, 1, write(b"saved intent")).unwrap();
        if tombstone {
            peer.ordinary(
                1,
                2,
                Action::Stage {
                    writes: vec![Write {
                        access: access(),
                        mutation: Mutation::Remove,
                        key: b"key".to_vec(),
                        value: Vec::new(),
                    }],
                },
            )
            .unwrap();
        }
        let transaction = peer.prepare(&store, 1);
        if let Some(outcome) = outcome {
            store
                .journal
                .apply(&Record::Decide {
                    transaction: transaction.clone(),
                    outcome,
                })
                .unwrap();
        }
        drop(server);
        drop(store);
        let recovered = persistent_store(root.path());
        assert!(recovered
            .journal
            .lookup(transaction.id)
            .unwrap()
            .unwrap()
            .unresolved());
        let server =
            RunningShard::start(recovered.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8)
                .unwrap();
        peer.endpoint = server.address().into();
        let outcome = outcome.unwrap_or(Outcome::Abort);
        // Admission first restores the saved native frame and locks. Only then
        // can this queued completion act on the coordinator's saved decision.
        peer.control(
            1,
            TransactionAction::Decide {
                transaction: transaction.clone(),
                outcome,
            },
        )
        .unwrap();
        let saved = recovered.journal.lookup(transaction.id).unwrap().unwrap();
        assert_eq!(saved.decision, Some(outcome));
        assert_eq!(saved.participant.unwrap().outcome, Some(outcome));
        let peer = Peer::new(network, server.address());
        let expected = if outcome == Outcome::Commit && !tombstone {
            Some(b"saved intent".to_vec())
        } else {
            None
        };
        assert!(
            matches!(peer.ordinary(2, 1, read()).unwrap(), Value::Point { value, .. } if value == expected)
        );
        peer.ordinary(2, 2, Action::Abort).unwrap();
        let cut = recovered.epochs.cut().unwrap();
        assert!(recovered.epochs.drained(cut).unwrap());
    }
}

#[test]
fn client_resolves_a_saved_commit_without_repeating_body_or_leaking_migration_pin() {
    use mako_runtime::client::Client;
    let log = Arc::new(FaultJournal::new(true, false));
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let mut worker = store.database.worker().unwrap();
    let mut client = Client::new(
        Arc::new(Network::default()),
        Default::default(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let target = Target {
        owner: 0,
        access: access(),
        log_id: 1,
    };
    let mut transaction = client.begin(store.clone(), &mut worker).unwrap();
    let id = transaction.id();
    transaction
        .mutate(&target, Mutation::Put, b"key", b"only once")
        .unwrap();
    assert_eq!(transaction.commit().unwrap_err().code, ErrorCode::Unknown);
    assert!(client.begin(store.clone(), &mut worker).is_err());
    let cut = store.epochs.cut().unwrap();
    assert!(!store.epochs.drained(cut).unwrap());
    log.fail_completion.store(false, Ordering::Relaxed);
    assert_eq!(client.resolve(store.clone(), id).unwrap(), Outcome::Commit);
    assert!(store.epochs.drained(cut).unwrap());
    assert_eq!(client.resolve(store.clone(), id).unwrap(), Outcome::Commit);
    client
        .run(store.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target, b"key")?.as_deref(),
                Some(b"only once".as_slice())
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn prepared_worker_panic_fences_admission_and_preserves_decision_and_migration_pin() {
    let log = Arc::new(FaultJournal::new(false, true));
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 2, 8).unwrap();
    let peer = Peer::new(network.clone(), server.address());
    peer.ordinary(1, 1, write(b"saved intent")).unwrap();
    let transaction = peer.prepare(&store, 1);
    assert_eq!(
        peer.decide(&store, &transaction, Outcome::Commit)
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    let entry = log.lookup(transaction.id).unwrap().unwrap();
    assert_eq!(entry.decision, Some(Outcome::Commit));
    assert!(entry.unresolved());
    let cut = store.epochs.cut().unwrap();
    assert!(!store.epochs.drained(cut).unwrap());
    // A different stream would otherwise be able to execute after the failed
    // worker's native Drop released its writes.
    let reply = network
        .call(
            server.address(),
            Message::OpenStream {
                stream: Stream { node: 0, worker: 1 },
                nonce: 99,
            },
            Duration::from_secs(5),
        )
        .unwrap();
    assert!(matches!(
        reply,
        Reply::Error(Error {
            code: ErrorCode::Unknown,
            ..
        })
    ));
    assert!(log
        .apply(&Record::Decide {
            transaction,
            outcome: Outcome::Abort
        })
        .is_err());
    store.shutdown();
}

#[cfg(feature = "logging")]
#[path = "support/manager_process.rs"]
mod manager_process;

#[cfg(feature = "logging")]
#[test]
fn shard_removal_preserves_a_prepared_vote_and_completes_its_saved_commit() {
    use mako_runtime::{
        manager::{
            registry::{core, Action as RegistryAction, Change},
            Manifest,
        },
        migration::{Kind, RunningMigration, Schema, TableSpec},
    };
    use std::collections::BTreeMap;
    let schema = Schema::new(
        vec![TableSpec {
            id: 1,
            name: "reference".into(),
            kind: Kind::Replicated,
            warehouse: false,
            initial_owner: 0,
        }],
        2,
        0,
    )
    .unwrap();
    schema.install().unwrap();
    let store = Store::new(0, true, Arc::new(MemoryLog::new(0))).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 2, 1, 8).unwrap();
    let other = Store::new(1, true, Arc::new(MemoryLog::new(1))).unwrap();
    let other = provision(other);
    let other_server =
        RunningShard::start(other.clone(), network.clone(), &mako_test_ports::address(), 2, 1, 8).unwrap();
    let endpoints = BTreeMap::from([
        (0, server.address().to_owned()),
        (1, other_server.address().to_owned()),
    ]);
    let manager = manager_process::Manager::start(Manifest {
        workers: 1,
        nodes: 2,
        tables: schema.table_specs(),
        warehouses_per_shard: 0,
        peers: endpoints.clone(),
        replica_groups: BTreeMap::new(),
        durable_shards: false,
    });
    let host = RunningMigration::start(
        store.clone(),
        schema.clone(),
        network.clone(),
        endpoints.clone(),
        manager.connection.clone(),
    )
    .unwrap();
    let other_host = RunningMigration::start(
        other.clone(),
        schema,
        network.clone(),
        endpoints,
        manager.connection.clone(),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !host.ready() || !other_host.ready() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let peer = Peer::new(network, server.address());
    peer.ordinary(1, 1, write(b"prepared before drain"))
        .unwrap();
    let transaction = peer.prepare(&store, 1);
    manager
        .connection
        .change(&Change {
            client: 99,
            sequence: 1,
            expected_version: 0,
            action: RegistryAction::Drain(0),
        })
        .unwrap();
    let remove = Change {
        client: 99,
        sequence: 2,
        expected_version: 1,
        action: RegistryAction::Remove(0),
    };
    assert!(!manager.connection.change(&remove).unwrap().complete);
    // Force several reconciliation attempts without waiting for idle timeout.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            manager.connection.registry().unwrap().phase(0),
            core::REMOVING
        );
        let entry = store.journal.lookup(transaction.id).unwrap().unwrap();
        assert!(entry.unresolved());
        assert_eq!(entry.decision, None);
    }
    manager
        .connection
        .change(&Change {
            client: 99,
            sequence: 3,
            expected_version: 2,
            action: RegistryAction::Drain(1),
        })
        .unwrap();
    let other_remove = Change {
        client: 99,
        sequence: 4,
        expected_version: 3,
        action: RegistryAction::Remove(1),
    };
    manager.connection.change(&other_remove).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !manager.connection.change(&other_remove).unwrap().complete {
        assert!(
            std::time::Instant::now() < deadline,
            "a prepared shard cannot block an unrelated retirement"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        manager.connection.registry().unwrap().phase(0),
        core::REMOVING
    );
    assert_eq!(
        peer.decide(&store, &transaction, Outcome::Commit).unwrap(),
        TransactionValue::Completed(Outcome::Commit)
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !manager.connection.change(&remove).unwrap().complete {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        manager.connection.registry().unwrap().phase(0),
        core::REMOVED
    );
    assert!(
        peer.ordinary(2, 1, read()).is_err(),
        "removed cannot admit a new body"
    );
    // Historical completion is still idempotently available at the endpoint.
    assert_eq!(
        peer.decide(&store, &transaction, Outcome::Commit).unwrap(),
        TransactionValue::Completed(Outcome::Commit)
    );
    let entry = store.journal.lookup(transaction.id).unwrap().unwrap();
    assert_eq!(entry.decision, Some(Outcome::Commit));
    assert!(!entry.unresolved());
    drop(server);
    drop(other_server);
    drop(host);
    drop(other_host);
}

#[test]
fn historical_participant_rejects_writes_and_two_phase_prepare() {
    let log = Arc::new(FaultJournal::new(false, false));
    let store = Store::new(0, false, log.clone()).unwrap();
    let store = provision(store);
    let network = Arc::new(Network::default());
    let server =
        RunningShard::start(store.clone(), network.clone(), &mako_test_ports::address(), 1, 1, 8).unwrap();
    let peer = Peer::new(network, server.address());
    let historical = Action::SnapshotGet {
        access: access(),
        key: b"key".to_vec(),
        timestamp: sto_core::clock::MakoTimestamp::new(100, 2, 1).unwrap(),
    };
    assert!(
        matches!(peer.ordinary(1, 1, historical.clone()).unwrap(), Value::Point { value: Some(v), .. } if v == b"historical")
    );
    assert_eq!(
        peer.control(1, TransactionAction::Lock).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(
        peer.ordinary(1, 2, write(b"forbidden")).unwrap_err().code,
        ErrorCode::Invalid
    );
    peer.ordinary(1, 3, Action::Abort).unwrap();
    peer.ordinary(2, 1, write(b"private")).unwrap();
    assert_eq!(
        peer.ordinary(2, 2, historical.clone()).unwrap_err().code,
        ErrorCode::Invalid
    );
    peer.ordinary(2, 3, Action::Abort).unwrap();
    assert!(matches!(
        peer.ordinary(3, 1, read()).unwrap(),
        Value::Point { value: None, .. }
    ));
    peer.ordinary(3, 2, Action::Abort).unwrap();
    peer.ordinary(4, 1, read()).unwrap();
    peer.control(4, TransactionAction::Lock).unwrap();
    assert_eq!(
        peer.ordinary(4, 2, historical).unwrap_err().code,
        ErrorCode::Busy
    );
    // The frozen-lane refusal happens before consuming sequence 2.
    peer.ordinary(4, 2, Action::Abort).unwrap();
    assert!(log.entries().unwrap().is_empty());
    let cut = store.epochs.cut().unwrap();
    assert!(store.epochs.drained(cut).unwrap());
}
