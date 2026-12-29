#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]

use mako_runtime::{
    log::{self, Log, Mode, RecoveryIdentity},
    node::{Config, EngineConfig},
    redo::Row,
    storage::{CommitLog, Store},
    wire,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use sto_core::{
    clock::{
        distributed::{CommitTime, DistributedTerm},
        MakoTimestamp,
    },
    protocol::journal::{Journal, Member, Outcome, Record, Transaction, TransactionId, VERSION},
    protocol::sessions::SessionKey,
};

#[path = "support/truncation.rs"]
mod truncation;

fn config(root: &Path) -> Config {
    serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data")},
        "persistence":{"directory":root,"create":false,"sync_writes":true},
        "owner":0,"nodes":1,"listen":"127.0.0.1:0",
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap()
}
fn start(root: &Path, create: bool, raft: bool) -> (Arc<Log<Mode>>, Arc<Store>) {
    let c = config(root);
    let db = mako_storage_rocksdb::database_with_tables(
        root.join("data"),
        0,
        true,
        &[sto_rocksdb::Table {
            id: 1,
            name: "rows".to_owned(),
        }],
    )
    .unwrap();
    let log = Log::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(0, false, log.clone(), db).unwrap();
    if create {
        // This row predates the journal and is recoverable only from the base.
        let mut worker = store.database.worker().unwrap();
        let table = store
            .open(
                &mut worker,
                wire::TableKey {
                    table: 1,
                    warehouse: 0,
                },
                1,
            )
            .unwrap();
        let mut tx = worker.begin().unwrap();
        tx.put(&table.tree, b"bootstrap", b"seed").unwrap();
        tx.commit().unwrap();
    }
    let mode = if raft {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap().to_string();
        drop(socket);
        Mode::Raft(raft_host::Config {
            group: 91,
            node: 3,
            directory: root.join("log"),
            create,
            listen: address.clone(),
            peers: vec![raft_host::Peer { id: 3, address, endpoint: String::new() }],
            ..Default::default()
        })
    } else {
        Mode::Local(raft_host::LocalConfig {
            directory: root.join("log"),
            group: 0,
            initial_state: [0; 32],
            create,
            sync_writes: true,
        })
    };
    let schema = wire::encode(&(c.owner, c.nodes, c.warehouses_per_shard, &c.tables)).unwrap();
    log.start_engine(mode, &store, c.schema().unwrap(), schema)
        .unwrap();
    let timeout = Instant::now() + Duration::from_secs(15);
    while !log.ready() {
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(10));
    }
    (log, store)
}
fn transaction<L: CommitLog + ?Sized>(log: &Arc<L>, id: u64) -> Transaction {
    transaction_number(log, SessionKey::from(23), id)
}
fn transaction_number<L: CommitLog + ?Sized>(
    log: &Arc<L>,
    session: SessionKey,
    id: u64,
) -> Transaction {
    let status = log.replica_status(0);
    assert!(status.healthy && status.leader);
    Transaction {
        version: VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 1,
            incarnation: session.id,
            attempt: id,
            token: session.token,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(id, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            lease: status.term,
            endpoints: vec!["127.0.0.1:1".to_owned()],
        }],
    }
}

fn prepare<L: CommitLog + ?Sized>(
    log: &Arc<L>,
    store: &Store,
    key: &[u8],
    value: Option<&[u8]>,
    id: u64,
) -> (Transaction, mako_storage_api::Worker) {
    prepare_number(log, store, key, value, SessionKey::from(23), id)
}
fn prepare_number<L: CommitLog + ?Sized>(
    log: &Arc<L>,
    store: &Store,
    key: &[u8],
    value: Option<&[u8]>,
    session: SessionKey,
    id: u64,
) -> (Transaction, mako_storage_api::Worker) {
    let transaction = transaction_number(log, session, id);
    let mut worker = store.database.worker().unwrap();
    let table = store
        .open(
            &mut worker,
            wire::TableKey {
                table: 1,
                warehouse: 0,
            },
            1,
        )
        .unwrap();
    let mut participant = worker.begin_participant(0).unwrap();
    let op = if value.is_some() {
        mako_storage_api::Mutation::Put
    } else {
        mako_storage_api::Mutation::Remove
    };
    assert!(participant
        .mutate(&table.tree, 1, op, key, value.unwrap_or_default(), false)
        .unwrap());
    participant.lock().unwrap();
    log.apply(&Record::Begin(transaction.clone())).unwrap();
    participant.validate().unwrap();
    let rows = participant
        .prepared_rows_for(transaction.id, transaction.commit_time)
        .unwrap();
    assert_eq!(
        rows,
        vec![Row {
            table: 1,
            key: key.to_vec(),
            value: value.map(Vec::from),
            commit_time: transaction.commit_time,
        }]
    );
    log.apply(&Record::Prepare {
        transaction: transaction.clone(),
        rows,
        receipt: None,
    })
    .unwrap();
    participant.retain();
    (transaction, worker)
}
fn append<L: CommitLog + ?Sized>(
    log: &Arc<L>,
    store: &Store,
    key: &[u8],
    value: Option<&[u8]>,
    id: u64,
    finish: bool,
) -> (Transaction, mako_storage_api::Worker) {
    let (transaction, mut worker) = prepare(log, store, key, value, id);
    log.apply(&Record::Decide {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    })
    .unwrap();
    if finish {
        complete(log, &transaction);
        let mut participant = worker.resume_participant().unwrap();
        participant
            .install(transaction.commit_time.timestamp())
            .unwrap();
        participant.finish(true).unwrap();
    }
    (transaction, worker)
}
fn complete<L: CommitLog + ?Sized>(log: &Arc<L>, tx: &Transaction) {
    log.apply(&Record::Complete {
        transaction: tx.clone(),
        outcome: Outcome::Commit,
    })
    .unwrap();
}
fn base(root: &Path, raft: bool) -> RecoveryIdentity {
    let (log, store) = start(root, true, raft);
    append(&log, &store, b"key", Some(b"base"), 1, true);
    append(&log, &store, b"gone", Some(b"old"), 2, true);
    let token = log.recovery_identity().unwrap();
    let assigned = log.status().unwrap().group;
    assert_ne!(assigned, if raft { 91 } else { 0 });
    assert_eq!(serde_json::to_value(&token).unwrap()["group"], assigned);
    log.shutdown();
    token
}
fn remove_data(root: &Path) {
    fs::remove_file(root.join("data")).unwrap();
    fs::remove_dir_all(root.join("data.mako")).unwrap();
}
fn read<L: CommitLog + ?Sized>(log: &Arc<L>, key: &[u8], at: u64) -> Option<Vec<u8>> {
    log.snapshot_get(1, key, MakoTimestamp::new(at, 0, 1).unwrap())
        .unwrap()
}

#[test]
fn rebuild_child() {
    let Some(root) = std::env::var_os("MAKO_REBUILD_TEST_ROOT").map(PathBuf::from) else {
        return;
    };
    if std::env::var_os("MAKO_REBUILD_CRASH").is_some() {
        let token = serde_json::from_slice(&fs::read(root.join("token")).unwrap()).unwrap();
        log::rebuild(&config(&root), &token, &root.join("data")).unwrap();
        panic!("expected crash hook");
    }
    let (log, store) = start(&root, true, false);
    append(&log, &store, b"key", Some(b"base"), 1, true);
    append(&log, &store, b"gone", Some(b"old"), 2, true);
    let token = log.recovery_identity().unwrap();
    append(&log, &store, b"key", Some(b"suffix"), 3, true);
    append(&log, &store, b"gone", None, 4, true);
    let (unresolved, _committed_locks) =
        append(&log, &store, b"prepared", Some(b"invisible"), 5, false);
    let (pending, _pending_locks) = prepare(&log, &store, b"pending", Some(b"never"), 6);
    let committed = log.status().unwrap().committed;
    fs::write(
        root.join("ready.tmp"),
        serde_json::to_vec(&(token, unresolved, pending, committed)).unwrap(),
    )
    .unwrap();
    fs::rename(root.join("ready.tmp"), root.join("ready")).unwrap();
    loop {
        std::thread::park();
    }
}
fn kill_at_cut(root: &Path, cut: Option<&str>) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    if let Some(point) = cut {
        command.env("MAKO_REBUILD_CRASH", point);
    }
    kill_when_ready(
        root,
        command
            .args(["--exact", "rebuild_child"])
            .env("MAKO_REBUILD_TEST_ROOT", root),
    );
}
fn kill_when_ready(root: &Path, command: &mut Command) {
    use std::os::unix::process::ExitStatusExt;
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !root.join("ready").is_file() {
        assert!(child.try_wait().unwrap().is_none());
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fixture timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(9));
}

#[cfg(feature = "test-hooks")]
#[test]
fn interrupted_group_checkpoint_reclamation() {
    use mako_runtime::node::group::{Member, RunningGroup, StoragePlacement};
    fn open(root: &Path, create: bool) -> RunningGroup {
        let members = [7, 9]
            .into_iter()
            .map(|id| {
                let mut config = config(root);
                config.persistence.as_mut().unwrap().create = create;
                config.engine = EngineConfig::RocksDb {
                    directory: root.join("databases").join(id.to_string()),
                    masstree: false,
                };
                Member {
                    id,
                    config,
                    placement: StoragePlacement::Local,
                }
            })
            .collect();
        RunningGroup::start(members, StoragePlacement::Local).unwrap()
    }
    const ROOT: &str = "MAKO_GROUP_RECLAIM_ROOT";
    if let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) {
        let group = open(&root, true);
        let active = group.handle(7).unwrap();
        let log = &active.store.log;
        append(log, &active.store, b"key", Some(b"first"), 1, true);
        let (index, term) = group.checkpoint().unwrap();
        // Every record so far belongs to 7. Use an actual lagging receiver
        // to reproduce the unselected copy left by older checkpoint creation.
        let name = format!("install-{index}-{term}");
        let old = root.join("databases/7.mako").join(&name);
        assert!(!old.exists());
        let mut images = fs::read_dir(root.join("log/checkpoints")).unwrap();
        let source = images
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("db-0000000000000007");
        assert!(images.next().is_none());
        let receiver = root.with_file_name("receiver");
        let db = sto_rocksdb::Database::open_distributed(&receiver, 0, true).unwrap();
        db.validate_checkpoint(&source, sto_rocksdb::Position { index, term })
            .unwrap();
        drop(db);
        fs::rename(sto_rocksdb::control_path(&receiver).join(name), old).unwrap();
        append(log, &active.store, b"key", Some(b"second"), 2, true);
        group.checkpoint().unwrap();
        panic!("missed reclamation cut");
    }
    for point in [
        "before-rename",
        "renamed",
        "synced",
        "unlinked",
        "removed",
        "finished",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("group");
        kill_when_ready(
            tmp.path(),
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "interrupted_group_checkpoint_reclamation"])
                .env(ROOT, &root)
                .env("STO_ROCKS_RECLAIM_CRASH", point)
                .env("STO_ROCKS_RECLAIM_READY", tmp.path().join("ready")),
        );
        assert_eq!(fs::read_to_string(tmp.path().join("ready")).unwrap(), point);
        let controller = root.join("databases/7.mako");
        let discard = controller.join(".mako-reclaim");
        let old = fs::read_dir(&controller)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.file_name().as_encoded_bytes().starts_with(b"install-"));
        assert_eq!(old.is_some(), point == "before-rename", "{point}");
        assert_eq!(
            discard.is_dir(),
            matches!(point, "renamed" | "synced" | "unlinked"),
            "{point}"
        );
        if discard.is_dir() {
            assert!(discard.join("CURRENT").is_file());
            assert_eq!(
                discard.join("STO-CHECKPOINT").is_file(),
                point != "unlinked"
            );
        }
        for retry in 0..2 {
            let group = open(&root, false);
            assert!(!discard.exists());
            let active = group.handle(7).unwrap();
            assert_eq!(read(&active.store.log, b"key", 1), Some(b"first".to_vec()));
            assert_eq!(read(&active.store.log, b"key", 2), Some(b"second".to_vec()));
            assert_eq!(read(&group.handle(9).unwrap().store.log, b"key", 2), None);
            if retry == 0 {
                group.checkpoint().unwrap();
                assert!(old.as_ref().is_none_or(|e| !e.path().exists()));
            }
        }
    }
}
#[test]
fn killed_after_decision_rebuilds_checkpoint_and_committed_suffix() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    kill_at_cut(root, None);
    let (token, tx, pending, expected): (
        RecoveryIdentity,
        Transaction,
        Transaction,
        raft_host::Position,
    ) = serde_json::from_slice(&fs::read(root.join("ready")).unwrap()).unwrap();
    remove_data(root);
    let config = config(root);
    assert!(log::recovery_identity(&config).is_err());
    let p = log::rebuild_with(&config, &token, &root.join("data"), |image, position| {
        assert_eq!(position, expected);
        assert!(image.join("CURRENT").is_file());
        assert!(
            log::rebuild(&config, &token, &root.join("race")).is_err(),
            "journal still locked"
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(p, expected);
    {
        let (log, store) = start(root, false, false);
        assert_eq!(log.materialized_position().unwrap(), expected);
        let native = mako_storage_rocksdb::native_database(&store.database).unwrap();
        let mut worker = native.attach_worker().unwrap();
        assert_eq!(
            worker.begin().unwrap().get(1, b"bootstrap").unwrap(),
            Some(b"seed".to_vec())
        );
        assert_eq!(read(&log, b"key", 2), Some(b"base".to_vec()));
        assert_eq!(read(&log, b"key", 5), Some(b"suffix".to_vec()));
        assert_eq!(read(&log, b"gone", 2), Some(b"old".to_vec()));
        assert_eq!(read(&log, b"gone", 5), None);
        assert_eq!(read(&log, b"prepared", 5), None);
        // Both the checkpoint and replayed suffix retain only the digest for
        // a completed participant. The two in-doubt intents still need redo.
        let entries = log.entries().unwrap();
        assert_eq!(entries.len(), 6);
        for entry in entries {
            let live = entry.unresolved();
            let p = entry.participant.unwrap();
            assert_eq!(p.rows.is_some(), live);
            assert_eq!(p.rows_digest.is_some(), !live);
        }
        let saved = log.lookup(tx.id).unwrap().unwrap();
        assert!(saved.unresolved());
        assert_eq!(saved.decision, Some(Outcome::Commit));
        let prepared = log.lookup(pending.id).unwrap().unwrap();
        assert!(prepared.unresolved());
        assert_eq!(prepared.decision, None);
        log.apply(&Record::Decide {
            transaction: pending.clone(),
            outcome: Outcome::Abort,
        })
        .unwrap();
        log.apply(&Record::Complete {
            transaction: pending.clone(),
            outcome: Outcome::Abort,
        })
        .unwrap();
        complete(&log, &tx);
        assert!(!log.lookup(tx.id).unwrap().unwrap().unresolved());
        append(&log, &store, b"after", Some(b"new"), 7, true);
        log.shutdown();
    }
    let (log, _store) = start(root, false, false);
    assert_eq!(read(&log, b"after", 7), Some(b"new".to_vec()));
    assert_eq!(read(&log, b"prepared", 7), Some(b"invisible".to_vec()));
    assert_eq!(read(&log, b"pending", 7), None);
    assert!(!log.lookup(pending.id).unwrap().unwrap().unresolved());
    for entry in log.entries().unwrap() {
        let p = entry.participant.unwrap();
        assert!(p.rows.is_none() && p.rows_digest.is_some());
        assert_eq!(p.outcome, entry.decision);
    }
    log.shutdown();
}
#[test]
fn rebuild_from_a_prepared_checkpoint_restores_sessions_and_retired_numbers() {
    use sto_core::protocol::sessions::{Kind, Limits};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (log, store) = start(root, true, false);
    let sessions = log.sessions().unwrap();
    let expired = sessions.open(Kind::Client).unwrap();
    sessions
        .configure(Limits {
            idle_ms: 1,
            ..Limits::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    let limits = Limits {
        window: 1,
        max_sessions: 2,
        ..Limits::default()
    };
    sessions.configure(limits).unwrap();
    let id = sessions.open(Kind::Client).unwrap();
    let (first, worker) = prepare_number(&log, &store, b"key", Some(b"one"), id, 1);
    let token = log.recovery_identity().unwrap();
    let commit = |tx: &Transaction, mut worker: mako_storage_api::Worker| {
        log.apply(&Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
        complete(&log, tx);
        let mut participant = worker.resume_participant().unwrap();
        participant.install(tx.commit_time.timestamp()).unwrap();
        participant.finish(true).unwrap();
    };
    commit(&first, worker);
    let permit = log.admit().unwrap();
    let next = TransactionId {
        attempt: 2,
        ..first.id
    };
    let ticket = sessions
        .reserve(next, 1, Kind::Client, permit.authority().unwrap())
        .unwrap();
    let (second, worker) = prepare_number(&log, &store, b"key", Some(b"two"), id, 2);
    commit(&second, worker);
    drop((ticket, permit));
    let expected = log.entries().unwrap();
    assert_eq!(expected.len(), 1);
    log.shutdown();
    drop((store, log));
    remove_data(root);
    log::rebuild(&config(root), &token, &root.join("data")).unwrap();

    let (log, _store) = start(root, false, false);
    assert_eq!(log.sessions().unwrap().limits().unwrap(), limits);
    assert_eq!(log.entries().unwrap(), expected);
    assert_eq!(read(&log, b"key", 2), Some(b"two".to_vec()));
    assert_eq!(
        log.lookup(first.id).unwrap_err().code,
        wire::ErrorCode::OldNumber
    );
    assert_eq!(
        log.lookup(TransactionId {
            incarnation: expired.id,
            token: expired.token,
            ..first.id
        })
        .unwrap_err()
        .code,
        wire::ErrorCode::SessionExpired
    );
    complete(&log, &second);
    assert!(log.sessions().unwrap().open(Kind::Client).unwrap().id > id.id);
    log.shutdown();
}

#[test]
fn offline_enrollment_and_foreign_history_refusal() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let token = base(a.path(), false);
    let other = base(b.path(), false);
    assert_ne!(token, other);
    let c = config(a.path());
    assert_eq!(token, log::recovery_identity(&c).unwrap());
    let dest = a.path().join("rebuilt");
    let identity = a.path().join("log/base/IDENTITY");
    let saved = a.path().join("original-identity");
    fs::rename(&identity, &saved).unwrap();
    assert!(log::recovery_identity(&c).is_err());
    assert!(log::rebuild(&c, &token, &dest).is_err());
    assert!(!identity.exists());
    fs::rename(saved, identity).unwrap();
    assert!(log::rebuild(&c, &other, &dest).is_err());
    assert!(!dest.exists() && !sto_rocksdb::control_path(&dest).exists());
    let mut wrong = c.clone();
    wrong.tables[0].name = "other".to_owned();
    assert!(log::rebuild(&wrong, &token, &dest).is_err());
    wrong = c.clone();
    wrong.persistence.as_mut().unwrap().sync_writes = false;
    assert!(log::rebuild(&wrong, &token, &dest).is_err());
    assert!(log::rebuild(&c, &token, &a.path().join("log/nested")).is_err());
    let old = a.path().join("data");
    assert!(log::rebuild(&c, &token, &old).is_err());
    remove_data(a.path());
    let retry = a.path().join("retry");
    log::rebuild(&c, &token, &retry).unwrap();
    let checkpoint = fs::read_dir(a.path().join("log/checkpoints"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(checkpoint.join("CURRENT"), b"bad").unwrap();
    assert!(log::rebuild(&c, &token, &retry).is_err());
    assert!(log::rebuild(&c, &token, &dest).is_err());
    assert!(!dest.exists() && !sto_rocksdb::control_path(&dest).exists());
}
#[test]
fn enrollment_requires_a_checkpoint_and_retries_require_an_intact_image() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cfg = config(root);
    {
        let (log, store) = start(root, true, false);
        append(&log, &store, b"key", Some(b"base"), 1, true);
        log.shutdown();
    }
    assert!(log::recovery_identity(&cfg).is_err());
    let token = {
        let (log, _store) = start(root, false, false);
        let token = log.recovery_identity().unwrap();
        log.shutdown();
        token
    };
    let destination = root.join("recovered");
    let failed = log::rebuild_with(&cfg, &token, &destination, |_, _| {
        Err(wire::Error::new(
            wire::ErrorCode::Fatal,
            "forced importer error",
        ))
    });
    assert!(failed.is_err());
    log::rebuild(&cfg, &token, &destination).unwrap();
    fs::write(destination.join("CURRENT"), b"damaged").unwrap();
    assert!(log::rebuild_with(&cfg, &token, &destination, |_, _| {
        panic!("damaged native controller reached importer")
    })
    .is_err());
    assert_eq!(fs::read(destination.join("CURRENT")).unwrap(), b"damaged");
}
#[test]
fn stopped_raft_replica_replays_its_own_log_and_rejoins() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let token = base(root, true);
    {
        let (log, store) = start(root, false, true);
        append(&log, &store, b"key", Some(b"replicated"), 3, true);
        log.shutdown();
    }
    let mut c = config(root);
    c.persistence = None;
    c.replication = Some(mako_runtime::node::ReplicaConfig {
        promotion: Default::default(),
        directory: root.to_owned(),
        group: 91,
        id: 3,
        peers: vec![],
        address: None,
        listen: "unused".into(),
        create: false,
        sync_writes: true,
    });
    remove_data(root);
    let EngineConfig::RocksDb { directory, .. } = &c.engine else {
        unreachable!()
    };
    let mut wrong = serde_json::to_value(&token).unwrap();
    wrong["group"] = 91.into();
    let wrong = serde_json::from_value(wrong).unwrap();
    assert!(log::rebuild(&c, &wrong, directory).is_err());
    assert!(!directory.exists());
    assert!(!root.join("data.mako").exists());
    log::rebuild(&c, &token, directory).unwrap();
    let (log, _store) = start(root, false, true);
    assert_eq!(
        log.status().unwrap().group,
        serde_json::to_value(&token).unwrap()["group"]
    );
    assert_eq!(read(&log, b"key", 3), Some(b"replicated".to_vec()));
    log.shutdown();
}
#[test]
#[cfg(feature = "test-hooks")]
fn interrupted_publication_retries_without_overwriting_foreign_state() {
    for point in ["staging", "replay", "selector", "link"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let token = base(root, false);
        fs::write(root.join("token"), serde_json::to_vec(&token).unwrap()).unwrap();
        remove_data(root);
        kill_at_cut(root, Some(point));
        assert_eq!(fs::read_to_string(root.join("ready")).unwrap(), point);
        log::rebuild(&config(root), &token, &root.join("data")).unwrap();
        let (log, _store) = start(root, false, false);
        assert_eq!(read(&log, b"key", 2), Some(b"base".to_vec()));
        log.shutdown();
    }
}

#[cfg(feature = "masstree-engine")]
#[path = "support/node_process.rs"]
mod node_process;

#[cfg(feature = "masstree-engine")]
#[test]
fn rebuilt_local_generation_switches_to_masstree_and_back() {
    use mako_runtime::gateway_client::GatewayClient;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let token = base(root, false);
    {
        let (log, store) = start(root, false, false);
        append(&log, &store, b"key", Some(b"suffix"), 3, true);
        log.shutdown();
    }
    remove_data(root);
    let mut c = config(root);
    log::rebuild(&c, &token, &root.join("data")).unwrap();
    for accelerated in [true, false] {
        let EngineConfig::RocksDb { masstree, .. } = &mut c.engine else {
            unreachable!()
        };
        *masstree = accelerated;
        let mut child = node_process::Process::start(c.clone());
        let mut client =
            GatewayClient::connect(child.address.clone(), Duration::from_secs(10)).unwrap();
        let target = client
            .resolve(wire::RouteRequest {
                table: Some(1),
                name: None,
                warehouse: 0,
                key: b"key".to_vec(),
            })
            .unwrap();
        assert_eq!(
            client.get(target.clone(), b"key").unwrap(),
            Some(b"suffix".to_vec())
        );
        if accelerated {
            client.put(target.clone(), b"after", b"masstree").unwrap();
        }
        assert_eq!(
            client.get(target, b"after").unwrap(),
            Some(b"masstree".to_vec())
        );
        child.stop();
    }
}

#[test]
fn unfinished_votes_survive_the_first_add_and_the_learners_checkpoint() {
    use mako_runtime::{
        node::{Handle, ReplicaConfig, ReplicaPeer, RunningNode},
        replication::ReplicaChange,
    };
    const WAIT: Duration = Duration::from_secs(30);
    let root = tempfile::tempdir().unwrap();
    let mut cfg = config(&root.path().join("first"));
    cfg.persistence.as_mut().unwrap().create = true;
    let first = RunningNode::start(cfg).unwrap();
    let founder = Handle::from(&first);
    let log = &first.store.log;
    append(log, &first.store, b"k", Some(b"old"), 10, true);
    append(log, &first.store, b"k", None, 20, true);
    let (pending, locks) = prepare(log, &first.store, b"k", Some(b"tentative"), 30);
    let (decided, more_locks) = append(log, &first.store, b"x", Some(b"decided"), 40, false);
    drop((locks, more_locks));
    let saved = log.lookup(pending.id).unwrap().unwrap();
    let committed = log.lookup(decided.id).unwrap().unwrap();
    assert!(saved.unresolved() && committed.unresolved());
    assert_eq!(committed.decision, Some(Outcome::Commit));
    log.checkpoint().unwrap();

    let [raft, endpoint] = [(); 2].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let address = raft.local_addr().unwrap().to_string();
    let mut second = config(&root.path().join("second"));
    second.listen = endpoint.local_addr().unwrap().to_string();
    drop((raft, endpoint));
    let change = |request| {
        let s = founder.raft_status().unwrap();
        founder.change_embedded_membership(s.term, s.membership.index, request, WAIT)
    };
    change(ReplicaChange::AddLearner {
        id: 2,
        raft: address.clone(),
        endpoint: second.listen.clone(),
    })
    .unwrap();
    assert_eq!(log.lookup(pending.id).unwrap().unwrap(), saved);
    assert_eq!(log.lookup(decided.id).unwrap().unwrap(), committed);
    let added = founder.raft_status().unwrap();
    let me = &added.membership.voters[0];
    second.replication = Some(ReplicaConfig {
        promotion: Default::default(),
        group: added.group,
        id: 2,
        listen: address,
        address: None,
        peers: vec![ReplicaPeer {
            id: me.id,
            address: me.address.clone(),
            endpoint: me.endpoint.clone(),
        }],
        directory: second.persistence.take().unwrap().directory,
        create: true,
        sync_writes: true,
    });
    let learner = RunningNode::start(second).unwrap();
    let survivor = Handle::from(&learner);
    let deadline = Instant::now() + WAIT;
    loop {
        let s = survivor.raft_status().unwrap();
        if s.checkpoint.index >= added.membership.index && s.applied.index >= added.committed.index
        {
            match change(ReplicaChange::Promote(2)) {
                Ok(()) => break,
                Err(error) => assert_eq!(error.code, wire::ErrorCode::Busy, "{error}"),
            }
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Err(error) = change(ReplicaChange::Remove(1)) {
        // A departing leader can step down before replying.
        assert_eq!(error.code, wire::ErrorCode::Unknown, "{error}");
    }
    let deadline = Instant::now() + WAIT;
    while survivor
        .check_authority(Duration::from_millis(250))
        .is_err()
    {
        assert!(Instant::now() < deadline, "{:?}", survivor.raft_status());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(survivor.raft_status().unwrap().membership.removed, [1]);
    drop((founder, first));

    // This engine never held the original locks. Both a pending vote and
    // a commit awaiting participant completion must still own their rows.
    let log = &learner.store.log;
    assert_eq!(log.lookup(pending.id).unwrap().unwrap(), saved);
    assert_eq!(log.lookup(decided.id).unwrap().unwrap(), committed);
    assert_eq!(read(log, b"k", 10), Some(b"old".to_vec()));
    assert_eq!(read(log, b"k", 40), None);
    assert_eq!(read(log, b"x", 40), None);
    for (id, key) in [(50, b"k"), (51, b"x")] {
        let tx = transaction(log, id);
        let mut worker = learner.store.database.worker().unwrap();
        let table = learner
            .store
            .open(
                &mut worker,
                wire::TableKey {
                    table: 1,
                    warehouse: 0,
                },
                1,
            )
            .unwrap();
        let mut p = worker.begin_participant(0).unwrap();
        assert!(p
            .mutate(
                &table.tree,
                1,
                mako_storage_api::Mutation::Put,
                key,
                b"late",
                false
            )
            .unwrap());
        p.lock().unwrap();
        p.validate().unwrap();
        let rows = p.prepared_rows_for(tx.id, tx.commit_time).unwrap();
        log.apply(&Record::Begin(tx.clone())).unwrap();
        let before = survivor.raft_status().unwrap().applied;
        let err = log
            .apply(&Record::Prepare {
                transaction: tx.clone(),
                rows,
                receipt: None,
            })
            .unwrap_err();
        assert_eq!(err.code, wire::ErrorCode::Conflict, "{err}");
        assert!(err.message.contains("unfinished transaction"), "{err}");
        assert_eq!(survivor.raft_status().unwrap().applied, before);
        p.finish(false).unwrap();
        log.apply(&Record::Decide {
            transaction: tx,
            outcome: Outcome::Abort,
        })
        .unwrap();
    }
    // An exact retry is an existing vote. Completion releases ownership.
    let retry = Record::Prepare {
        transaction: pending.clone(),
        rows: saved.participant.as_ref().unwrap().rows.clone().unwrap(),
        receipt: None,
    };
    assert_eq!(log.apply(&retry).unwrap(), saved);
    log.apply(&Record::Decide {
        transaction: pending.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    log.apply(&Record::Complete {
        transaction: pending,
        outcome: Outcome::Abort,
    })
    .unwrap();
    complete(log, &decided);
    assert_eq!(read(log, b"x", 40), Some(b"decided".to_vec()));
    append(log, &learner.store, b"k", Some(b"free"), 60, true);
    assert_eq!(read(log, b"k", 60), Some(b"free".to_vec()));
}

#[test]
fn fresh_journal_vote_requires_the_exact_locked_participant_rows() {
    use mako_storage_api::{ErrorKind, Mutation};
    let dir = tempfile::tempdir().unwrap();
    let (log, store) = start(dir.path(), true, false);
    append(&log, &store, b"k", Some(b"old"), 10, true);
    append(&log, &store, b"k", None, 30, true);
    let mut worker = store.database.worker().unwrap();
    let table = store
        .open(
            &mut worker,
            wire::TableKey {
                table: 1,
                warehouse: 0,
            },
            1,
        )
        .unwrap();
    let mut p = worker.begin_participant(0).unwrap();
    assert!(p
        .mutate(&table.tree, 1, Mutation::Put, b"k", b"new", false)
        .unwrap());
    p.lock().unwrap();
    p.validate().unwrap();
    let stale = transaction(&log, 20);
    let next = transaction(&log, 31);
    let row = |tx: &Transaction, value: &[u8]| Row {
        table: 1,
        key: b"k".to_vec(),
        value: Some(value.to_vec()),
        commit_time: tx.commit_time,
    };
    let vote = |tx: &Transaction, value: &[u8]| Record::Prepare {
        transaction: tx.clone(),
        rows: vec![row(tx, value)],
        receipt: None,
    };
    log.apply(&Record::Begin(stale.clone())).unwrap();
    let before = log.status().unwrap().applied;
    let refusal = p
        .prepared_rows_for(stale.id, stale.commit_time)
        .unwrap_err();
    assert_eq!(refusal.kind, ErrorKind::Conflict);
    assert!(refusal.message.contains("StaleCommitTime"));
    assert_eq!(
        log.apply(&vote(&stale, b"new")).unwrap_err().code,
        wire::ErrorCode::Conflict
    );
    assert_eq!(log.status().unwrap().applied, before);
    assert!(log.lookup(stale.id).unwrap().unwrap().participant.is_none());
    log.apply(&Record::Decide {
        transaction: stale,
        outcome: Outcome::Abort,
    })
    .unwrap();
    p.finish(false).unwrap();

    // Retry as a new transaction. A forged redo cannot use this reservation.
    let mut p = worker.begin_participant(0).unwrap();
    assert!(p
        .mutate(&table.tree, 1, Mutation::Put, b"k", b"new", false)
        .unwrap());
    p.lock().unwrap();
    log.apply(&Record::Begin(next.clone())).unwrap();
    p.validate().unwrap();
    let before = log.status().unwrap().applied;
    for _ in 0..2 {
        assert_eq!(
            p.prepared_rows_for(next.id, next.commit_time).unwrap(),
            vec![row(&next, b"new")]
        );
    }
    assert_eq!(
        log.apply(&vote(&next, b"forged")).unwrap_err().code,
        wire::ErrorCode::Conflict
    );
    assert_eq!(log.status().unwrap().applied, before);
    assert!(log.lookup(next.id).unwrap().unwrap().participant.is_none());
    let exact = vote(&next, b"new");
    log.apply(&exact).unwrap();
    log.apply(&Record::Decide {
        transaction: next.clone(),
        outcome: Outcome::Commit,
    })
    .unwrap();
    complete(&log, &next);
    p.install(next.commit_time.timestamp()).unwrap();
    p.finish(true).unwrap();
    let saved = log.lookup(next.id).unwrap().unwrap();
    assert_eq!(log.apply(&exact).unwrap(), saved);
    assert_eq!(read(&log, b"k", 25), Some(b"old".to_vec()));
    assert_eq!(read(&log, b"k", 30), None);
    assert_eq!(read(&log, b"k", 31), Some(b"new".to_vec()));
    log.shutdown();
}
