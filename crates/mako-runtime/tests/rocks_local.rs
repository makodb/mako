#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]
use mako_runtime::{
    client::Client,
    log::LocalLog,
    migration::{Kind, Schema, TableSpec},
    rpc::Network,
    storage::Store,
    wire::*,
};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
#[path = "support/session_recovery.rs"]
mod session_recovery;
#[path = "support/local_sessions.rs"]
mod sessions;
fn target() -> Target {
    Target {
        owner: 0,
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
fn attach(store: &Arc<Store>, create: bool) -> Arc<Schema> {
    let mut w = store.database.worker().unwrap();
    let table = store.open(&mut w, target().access.table, 1).unwrap();
    if create {
        let mut tx = w.begin().unwrap();
        tx.put(&table.tree, b"bootstrap", b"seed").unwrap();
        tx.commit().unwrap();
    }
    Schema::new(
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
    .unwrap()
}
fn local_config(root: &Path, create: bool) -> raft_host::LocalConfig {
    raft_host::LocalConfig {
        initial_state: [0; 32],
        group: 77,
        directory: root.join("log"),
        create,
        sync_writes: true,
    }
}
fn start(root: &Path, create: bool) -> (Arc<LocalLog>, Arc<Store>) {
    start_with_sync(root, create, true)
}
fn start_with_sync(root: &Path, create: bool, sync_writes: bool) -> (Arc<LocalLog>, Arc<Store>) {
    let log = LocalLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_rocksdb::database(root.join("data"), 0, sync_writes).unwrap(),
    )
    .unwrap();
    let schema = attach(&store, create);
    log.start_engine(
        raft_host::LocalConfig { sync_writes, ..local_config(root, create) },
        &store,
        schema,
        b"checkpoint fixture".to_vec(),
    )
    .unwrap();
    (log, store)
}
fn client() -> Client {
    Client::new(
        Arc::new(Network::default()),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap()
}
fn put(store: &Arc<Store>, key: &[u8], value: &[u8]) {
    let mut worker = store.database.worker().unwrap();
    client()
        .run(store.clone(), &mut worker, |tx| {
            tx.mutate(&target(), Mutation::Put, key, value).map(|_| ())
        })
        .unwrap();
}
fn get(store: &Arc<Store>, key: &[u8]) -> Option<Vec<u8>> {
    let mut worker = store.database.worker().unwrap();
    client()
        .run(store.clone(), &mut worker, |tx| tx.get(&target(), key))
        .unwrap()
}
fn stop(log: Arc<LocalLog>, store: Arc<Store>) {
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
}

#[test]
fn automatic_truncation_bounds_metadata_over_many_overwrites() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start_with_sync(root.path(), true, false);
    let mut writer = client();
    let mut worker = store.database.worker().unwrap();
    let mut last_cut = 0;
    for batch in 0..4u64 {
        log.set_checkpoint_bytes(32768).unwrap();
        for i in 0..256u64 {
            let value = (batch * 256 + i).to_be_bytes();
            writer.run(store.clone(), &mut worker, |tx| {
                tx.mutate(&target(), Mutation::Put, b"hot", &value).map(drop)
            }).unwrap();
        }
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while log.status().unwrap().checkpoint.index <= last_cut {
            assert!(std::time::Instant::now() < until, "{:?}", log.status());
            std::thread::sleep(Duration::from_millis(10));
        }
        // Order a low threshold to drain even the last partial interval.
        log.set_checkpoint_bytes(1).unwrap();
        let through = log.status().unwrap().applied;
        loop {
            let s = log.status().unwrap();
            assert!(s.failure.is_none() && s.log.checkpoint_error.is_none(), "{s:?}");
            if s.checkpoint == through && !s.log.checkpointing {
                assert_eq!(s.log.retained_bytes, 0);
                break;
            }
            assert!(std::time::Instant::now() < until, "{s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(through.index >= last_cut + 1024);
        last_cut = through.index;
        assert_eq!(sessions::metadata(&store, 1), 1);
        assert_eq!(sessions::metadata(&store, 2), 1);
        assert_eq!(sessions::metadata(&store, 4), 1);
        assert_eq!(sessions::metadata(&store, 6), 1);
    }
    drop(worker);
    stop(log, store);
    let (log, store) = start_with_sync(root.path(), false, false);
    let status = log.status().unwrap();
    assert_eq!(status.log.checkpoint_bytes, 1);
    assert_eq!(status.checkpoint.index, last_cut);
    assert_eq!(status.log.retained_bytes, 0);
    assert_eq!(sessions::metadata(&store, 1), 1);
    assert_eq!(get(&store, b"hot").unwrap(), 1023u64.to_be_bytes());
    stop(log, store);
}

#[test]
fn rocks_local_checkpoint_reopens_atomic_data_and_metadata() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    assert_eq!(
        store.log.append(&[], CommitTime::ZERO).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(
        get(&store, b"bootstrap").as_deref(),
        Some(b"seed".as_slice())
    );
    put(&store, b"key", b"at checkpoint");
    put(&store, b"deleted", b"old");
    {
        let mut worker = store.database.worker().unwrap();
        client()
            .run(store.clone(), &mut worker, |tx| {
                tx.mutate(&target(), Mutation::Remove, b"deleted", b"")
                    .map(|_| ())
            })
            .unwrap();
    }
    let cut = log.checkpoint().unwrap();
    assert!(cut.index > 1);
    assert_eq!(log.checkpoint().unwrap(), cut);
    put(&store, b"key", b"in suffix");
    stop(log, store);
    assert!(!root.path().join("rows").exists());
    assert!(root.path().join("log/checkpoints").is_dir());
    let (log, store) = start(root.path(), false);
    assert_eq!(
        get(&store, b"bootstrap").as_deref(),
        Some(b"seed".as_slice())
    );
    assert_eq!(
        get(&store, b"key").as_deref(),
        Some(b"in suffix".as_slice())
    );
    assert_eq!(get(&store, b"deleted"), None);
    let later = log.checkpoint().unwrap();
    assert!(later.index > cut.index);
    stop(log, store);
    let (log, store) = start(root.path(), false);
    assert_eq!(
        get(&store, b"key").as_deref(),
        Some(b"in suffix".as_slice())
    );
    stop(log, store);
}

#[test]
fn replica_status_reports_recorded_faults_but_not_a_busy_log_gate() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let id = sto_core::protocol::journal::TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: 1,
        attempt: 1,
        token: [0; 2],
    };
    assert!(store.log.replica_status(0).healthy);
    // Publication runs its effect under the gate that log application, flushes
    // and checkpoints also hold. A probe arriving then must still see a healthy
    // replica: leader discovery treats an unhealthy leader as no leader at all.
    let mut while_held = None;
    store
        .log
        .publish(id, &mut || {
            while_held = Some(store.log.replica_status(0).healthy);
            Ok(())
        })
        .unwrap();
    assert_eq!(while_held, Some(true));
    // A failed publication is a recorded fault, and status keeps reporting it.
    let error = store
        .log
        .publish(id, &mut || {
            Err(Error::new(ErrorCode::Unknown, "injected publication fault"))
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Unknown);
    assert!(!store.log.replica_status(0).healthy);
    assert!(store.log.health().is_err());
    stop(log, store);
}

#[test]
fn persistent_log_rejects_a_proposal_from_another_admission_term() {
    use sto_core::protocol::{
        contracts::CommitLog,
        journal::{Journal, Member, Record, Transaction, TransactionId, VERSION},
    };
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    let permit = log.admit().unwrap();
    let term = permit.authority().unwrap();
    let transaction = Transaction {
        version: VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 99,
            attempt: 1,
            token: [0; 2],
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(2, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["127.0.0.1:1".into()],
            lease: 1,
        }],
    };
    assert_eq!(
        log.apply_at(&Record::Begin(transaction.clone()), term + 1)
            .unwrap_err()
            .code,
        ErrorCode::RouteChanged
    );
    assert!(log.lookup(transaction.id).unwrap().is_none());
    log.apply_at(&Record::Begin(transaction.clone()), term)
        .unwrap();
    assert!(log.lookup(transaction.id).unwrap().is_some());
    drop(permit);
    stop(log, store);
}

#[test]
fn restart_recovers_hlc_floor_from_a_transaction_without_user_rows() {
    use sto_core::protocol::journal::{
        Journal, Member, Record, Transaction, TransactionId, VERSION,
    };
    let floor = MakoTimestamp::new((1u64 << 60) + 9, 12345, 37).unwrap();
    if let Some(root) = std::env::var_os("MAKO_HLC_RECOVERY_CHILD") {
        let (log, store) = start(Path::new(&root), false);
        {
            let mut worker = store.database.worker().unwrap();
            let mut p = worker.begin_participant(0).unwrap();
            p.lock().unwrap();
            assert!(
                p.timestamp().unwrap() > floor,
                "recovered empty journal records must advance the allocator"
            );
            p.finish(false).unwrap();
        }
        stop(log, store);
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    log.apply(&Record::Begin(Transaction {
        version: VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 99,
            attempt: 1,
            token: [0; 2],
        },
        commit_time: CommitTime::new(floor, DistributedTerm::new(123).unwrap()),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["127.0.0.1:1".into()],
            lease: 1,
        }],
    }))
    .unwrap();
    stop(log, store);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "restart_recovers_hlc_floor_from_a_transaction_without_user_rows",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("MAKO_HLC_RECOVERY_CHILD", root.path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[path = "support/gateway_reads.rs"]
mod gateway_reads;

#[test]
fn gateway_read_cost_on_one_server() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true);
    gateway_reads::exercise(&store, target(), attach(&store, false), || {
        vec![gateway_reads::counts(&store, log.status().unwrap())]
    });
    stop(log, store);
}
