//! Saved cancellation at the actual native admission and storage boundaries.
use super::{get, start, stop, target};
use mako_runtime::{
    client::resolve_transaction, receiver::RunningShard, rpc::Network, storage::Store, wire::*,
};
use std::{path::Path, sync::Arc, time::Duration};
use sto_core::protocol::journal::{self, Member, Outcome, Record, Transaction, TransactionId};

struct Directory(Option<tempfile::TempDir>);
impl Directory {
    fn new() -> Self {
        Self(Some(tempfile::tempdir().unwrap()))
    }
    fn path(&self) -> &Path {
        self.0.as_ref().unwrap().path()
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "preserving failed cancellation fixture at {}",
                self.0.take().unwrap().keep().display()
            );
        }
    }
}

struct Peer {
    network: Arc<Network>,
    endpoint: String,
    nonce: u64,
    lease: u64,
}
impl Peer {
    fn new(network: Arc<Network>, endpoint: &str, nonce: u64) -> Self {
        let reply = network
            .call(
                endpoint,
                Message::OpenStream {
                    stream: Stream { node: 0, worker: 0 },
                    nonce,
                },
                Duration::from_secs(5),
            )
            .unwrap();
        let Reply::OpenStream(Ok(lease)) = reply else {
            panic!("claim: {reply:?}")
        };
        Self {
            network,
            endpoint: endpoint.to_owned(),
            nonce,
            lease,
        }
    }
    fn descriptor(&self) -> Transaction {
        Transaction {
            version: journal::VERSION,
            id: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: self.nonce,
                attempt: 1,
            },
            commit_time: sto_core::clock::distributed::CommitTime::new(
                sto_core::clock::MakoTimestamp::new((1 << 48) + 1, 123, 1).unwrap(),
                sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
            ),
            durable: true,
            members: vec![Member {
                owner: 0,
                endpoints: vec![self.endpoint.clone()],
                lease: self.lease,
            }],
        }
    }
    fn ordinary(&self, sequence: u64, action: Action) -> Result<Value> {
        match self.network.call(
            &self.endpoint,
            Message::Participant(Request {
                stream: Stream { node: 0, worker: 0 },
                identity: Identity {
                    incarnation: self.lease,
                    attempt: 1,
                    sequence,
                    term: 0,
                },
                action,
            }),
            Duration::from_secs(5),
        )? {
            Reply::Participant(response) => response.result,
            Reply::Error(error) => Err(error),
            other => panic!("ordinary: {other:?}"),
        }
    }
    fn control(&self, action: TransactionAction) -> Result<TransactionValue> {
        match self.network.call(
            &self.endpoint,
            Message::Transaction(TransactionRequest {
                id: self.descriptor().id,
                lease: self.lease,
                term: 0,
                action,
            }),
            Duration::from_secs(5),
        )? {
            Reply::Transaction(response) => response.result,
            Reply::Error(error) => Err(error),
            other => panic!("control: {other:?}"),
        }
    }
    fn save_abort(&self, store: &Store) {
        let transaction = self.descriptor();
        store
            .journal
            .apply(&Record::Begin(transaction.clone()))
            .unwrap();
        store
            .journal
            .apply(&Record::Decide {
                transaction,
                outcome: Outcome::Abort,
            })
            .unwrap();
    }
    fn complete(&self) {
        assert_eq!(
            self.control(TransactionAction::Decide {
                transaction: self.descriptor(),
                outcome: Outcome::Abort,
            })
            .unwrap(),
            TransactionValue::Completed(Outcome::Abort)
        );
    }
}

#[test]
fn saved_abort_before_first_request_fences_late_execution_and_prepare() {
    let root = Directory::new();
    let (log, store) = start(root.path(), true);
    let network = Arc::new(Network::default());
    let shard =
        RunningShard::start(store.clone(), network.clone(), "127.0.0.1:0", 1, 4, 64).unwrap();
    let peer = Peer::new(network.clone(), shard.address(), 421);
    peer.save_abort(&store);
    peer.complete();
    assert_eq!(
        peer.ordinary(1, Action::CaptureReadView { owner: 0 })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(peer
        .control(TransactionAction::Prepare(peer.descriptor()))
        .is_err());
    let entry = store.journal.lookup(peer.descriptor().id).unwrap().unwrap();
    let saved = entry.participant.unwrap();
    assert_eq!(saved.outcome, Some(Outcome::Abort));
    assert_eq!(saved.rows, None);
    let next = Peer::new(network.clone(), shard.address(), 422);
    next.ordinary(1, Action::CaptureReadView { owner: 0 })
        .unwrap();
    next.ordinary(2, Action::Abort).unwrap();
    drop(shard);
    drop(network);
    stop(log, store);
}

#[test]
fn saved_abort_releases_live_unprepared_effects_but_cannot_touch_a_successor() {
    let root = Directory::new();
    let (log, store) = start(root.path(), true);
    let network = Arc::new(Network::default());
    let shard =
        RunningShard::start(store.clone(), network.clone(), "127.0.0.1:0", 1, 4, 64).unwrap();
    let peer = Peer::new(network.clone(), shard.address(), 531);
    peer.ordinary(1, Action::CaptureReadView { owner: 0 })
        .unwrap();
    peer.ordinary(
        2,
        Action::Stage {
            writes: vec![Write {
                access: target().access,
                mutation: Mutation::Put,
                key: b"private".to_vec(),
                value: b"aborted".to_vec(),
            }],
        },
    )
    .unwrap();
    let cut = store.epochs.cut().unwrap();
    assert!(!store.epochs.drained(cut).unwrap());
    // An unconfirmed client message must not release any pin or effect.
    assert_eq!(
        peer.control(TransactionAction::Decide {
            transaction: peer.descriptor(),
            outcome: Outcome::Abort
        })
        .unwrap_err()
        .code,
        ErrorCode::Unknown
    );
    assert!(!store.epochs.drained(cut).unwrap());
    peer.save_abort(&store);
    peer.complete();
    assert!(store.epochs.drained(cut).unwrap());
    let next = Peer::new(network.clone(), shard.address(), 532);
    next.ordinary(1, Action::CaptureReadView { owner: 0 })
        .unwrap();
    let next_cut = store.epochs.cut().unwrap();
    peer.complete();
    assert!(
        !store.epochs.drained(next_cut).unwrap(),
        "old completion released its successor"
    );
    assert!(peer.ordinary(3, Action::Abort).is_err());
    let value = next
        .ordinary(
            2,
            Action::Get {
                access: target().access,
                key: b"private".to_vec(),
            },
        )
        .unwrap();
    assert!(matches!(value, Value::Point { value: None, .. }));
    next.ordinary(3, Action::Abort).unwrap();
    assert!(store.epochs.drained(next_cut).unwrap());
    drop(shard);
    drop(network);
    assert_eq!(get(&store, b"private"), None);
    stop(log, store);
}

#[test]
fn coordinator_restart_resolves_registration_without_prepare_as_abort() {
    let root = Directory::new();
    let (log, store) = start(root.path(), true);
    let transaction = Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 641,
            attempt: 1,
        },
        commit_time: sto_core::clock::distributed::CommitTime::new(
            sto_core::clock::MakoTimestamp::new((1 << 48) + 1, 123, 1).unwrap(),
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["127.0.0.1:1".into()],
            lease: 941,
        }],
    };
    store
        .journal
        .apply(&Record::Begin(transaction.clone()))
        .unwrap();
    stop(log, store);
    let (log, store) = start(root.path(), false);
    assert_eq!(
        resolve_transaction(
            Arc::new(Network::default()),
            store.clone(),
            transaction.id,
            Duration::from_secs(5)
        )
        .unwrap(),
        Outcome::Abort
    );
    let entry = store.journal.lookup(transaction.id).unwrap().unwrap();
    assert_eq!(entry.decision, Some(Outcome::Abort));
    assert_eq!(entry.participant.unwrap().outcome, Some(Outcome::Abort));
    assert!(store
        .journal
        .apply(&Record::Prepare {
            transaction,
            rows: vec![],
            receipt: None
        })
        .is_err());
    assert_eq!(get(&store, b"bootstrap"), Some(b"seed".to_vec()));
    stop(log, store);
}
