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
#[path = "support/shard_history.rs"]
mod shard_history;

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
                    history: Default::default(),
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
    const FIRST_US: &str = "MAKO_GROUP_RECLAIM_FIRST_US";
    if let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) {
        let first = std::env::var(FIRST_US).unwrap().parse::<u64>().unwrap();
        let group = open(&root, true);
        let active = group.handle(7).unwrap();
        let log = &active.store.log;
        append(log, &active.store, b"key", Some(b"first"), first, true);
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
        append(log, &active.store, b"key", Some(b"second"), first + 1, true);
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
        // append uses its id as Unix microseconds. Keep both versions inside
        // the default history window even if collection runs between writes.
        let first = u64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_micros()).unwrap();
        kill_when_ready(
            tmp.path(),
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "interrupted_group_checkpoint_reclamation"])
                .env(ROOT, &root)
                .env(FIRST_US, first.to_string())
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
            assert_eq!(
                read(&active.store.log, b"key", first),
                Some(b"first".to_vec())
            );
            assert_eq!(
                read(&active.store.log, b"key", first + 1),
                Some(b"second".to_vec())
            );
            assert_eq!(
                read(&group.handle(9).unwrap().store.log, b"key", first + 1),
                None
            );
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
        listen: "127.0.0.1:0".into(),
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
    // These synthetic commit times are microseconds after the epoch. Keep
    // the pre-vote history through the checkpoint and leadership change.
    log.history(Some(wire::HistoryOptions {
        window: Some(wire::HistoryWindow::KeepAll),
        ..Default::default()
    }))
    .unwrap();
    append(log, &first.store, b"k", Some(b"old"), 10, true);
    append(log, &first.store, b"k", None, 20, true);
    let (pending, locks) = prepare(log, &first.store, b"k", Some(b"tentative"), 30);
    let (decided, more_locks) = append(log, &first.store, b"x", Some(b"decided"), 40, false);
    drop((locks, more_locks));
    // Carry a real client session through admission alongside both older
    // votes. Leave its decision committed until only the successor remains.
    use sto_core::protocol::sessions::{Kind, Limits};
    let session = log.sessions().unwrap().open(Kind::Client).unwrap();
    let (numbered, reservation) =
        prepare_number(log, &first.store, b"number", Some(b"held"), session, 55);
    let incomplete = log
        .apply(&Record::Decide {
            transaction: numbered.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
    assert!(incomplete.unresolved());
    drop(reservation);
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
    assert_eq!(
        log.history(None).unwrap().window,
        wire::HistoryWindow::KeepAll
    );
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
    assert_eq!(log.lookup(numbered.id).unwrap().unwrap(), incomplete);
    let sessions = log.sessions().unwrap();
    assert_eq!(sessions.close(session).unwrap_err().code, wire::ErrorCode::SessionBusy);
    let pin = learner.store.read_snapshot_at(decided.commit_time.timestamp()).unwrap();
    survivor.set_checkpoint_bytes(1).unwrap();
    log.history(Some(wire::HistoryOptions {
        window: Some(wire::HistoryWindow::Seconds(0)),
        ..Default::default()
    }))
    .unwrap();
    // The reader pins the first pass. After that only the unfinished
    // decision prevents a cutoff through the last write at time 60.
    let at = numbered.commit_time.timestamp();
    let wait_cut = |target| {
        let deadline = Instant::now() + WAIT;
        loop {
            let status = log.history(None).unwrap();
            assert_eq!(status.oldest_unfinished, Some(at));
            assert!(status.cutoff <= target, "{status:?}");
            if status.cutoff == target {
                break;
            }
            assert!(Instant::now() < deadline, "{status:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_cut(decided.commit_time.timestamp());
    pin.check().unwrap();
    drop(pin);
    wait_cut(MakoTimestamp::new(54, u32::MAX, u32::MAX).unwrap());
    let cut = survivor.raft_status().unwrap().applied.index;
    let deadline = Instant::now() + WAIT;
    while survivor.raft_status().unwrap().checkpoint.index < cut {
        assert!(Instant::now() < deadline, "{:?}", survivor.raft_status());
        std::thread::sleep(Duration::from_millis(20));
    }
    sessions.configure(Limits { idle_ms: 1, ..Limits::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    sessions.expire_idle().unwrap();
    assert_eq!(log.lookup(numbered.id).unwrap().unwrap(), incomplete);
    sessions.configure(Limits::default()).unwrap();
    assert_eq!(read(log, b"number", 55), None);
    complete(log, &numbered);
    wait_beyond(&learner.store, MakoTimestamp::new(60, 0, 1).unwrap());
    let cutoff = log.history(None).unwrap().cutoff;
    assert_eq!(log.snapshot_get(1, b"number", cutoff).unwrap(), Some(b"held".to_vec()));
    let completed = log.lookup(numbered.id).unwrap().unwrap();
    assert!(!completed.unresolved());
    assert_eq!(completed.decision, Some(Outcome::Commit));
    sessions.close(session).unwrap();
    assert_eq!(log.lookup(numbered.id).unwrap_err().code, wire::ErrorCode::SessionExpired);
    assert_eq!(
        log.snapshot_get(1, b"k", cutoff).unwrap(),
        Some(b"free".to_vec())
    );
    assert_eq!(
        log.snapshot_get(1, b"x", cutoff).unwrap(),
        Some(b"decided".to_vec())
    );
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

#[test]
fn zero_window_replays_below_a_decided_unfinished_vote_and_keeps_its_install() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (token, txn) = {
        let (log, store) = start(root, true, false);
        append(&log, &store, b"k", Some(b"old"), 1, true);
        let token = log.recovery_identity().unwrap();
        let (txn, worker) = append(&log, &store, b"k", None, 5, false);
        drop(worker);
        log.shutdown();
        (token, txn)
    };
    let mut cfg = config(root);
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    history.window = Some(wire::HistoryWindow::Seconds(0));
    let expected = MakoTimestamp::new(4, u32::MAX, u32::MAX).unwrap();
    let position = {
        let node = mako_runtime::node::RunningNode::start(cfg.clone()).unwrap();
        let log = &node.store.log;
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let status = log.history(None).unwrap();
            assert_eq!(status.oldest_unfinished, Some(txn.commit_time.timestamp()));
            assert!(status.cutoff < txn.commit_time.timestamp());
            if status.cutoff == expected {
                assert_eq!(status.held_by, wire::HistoryLimit::UnfinishedTransaction);
                break;
            }
            assert!(Instant::now() < until, "{status:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            log.snapshot_get(1, b"k", expected).unwrap().as_deref(),
            Some(&b"old"[..])
        );
        log.history(Some(wire::HistoryOptions {
            window: Some(wire::HistoryWindow::KeepAll),
            ..Default::default()
        }))
        .unwrap();
        node.store
            .database
            .persistent()
            .unwrap()
            .position()
            .unwrap()
    };
    // Start from the original pre-decision image. Only the log suffix knows
    // the exact cutoff and settings. Replay cannot consult its own clock.
    remove_data(root);
    let p = log::rebuild(&cfg, &token, &root.join("data")).unwrap();
    assert_eq!((p.index, p.term), (position.index, position.term));
    let node = mako_runtime::node::RunningNode::start(cfg.clone()).unwrap();
    let log = &node.store.log;
    let status = log.history(None).unwrap();
    assert_eq!(status.cutoff, expected);
    assert_eq!(status.window, wire::HistoryWindow::KeepAll);
    assert_eq!(status.oldest_unfinished, Some(txn.commit_time.timestamp()));
    assert_eq!(
        log.lookup(txn.id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    complete(log, &txn);
    assert!(log.history(None).unwrap().oldest_unfinished.is_none());
    assert_eq!(
        log.snapshot_get(1, b"k", txn.commit_time.timestamp())
            .unwrap(),
        None
    );
    assert_eq!(
        log.snapshot_get(1, b"k", expected).unwrap().as_deref(),
        Some(&b"old"[..])
    );
    let old = MakoTimestamp::new(4, 0, 1).unwrap();
    assert_eq!(
        log.snapshot_get(1, b"k", old).unwrap_err().code,
        wire::ErrorCode::SnapshotTooOld
    );
    log.checkpoint().unwrap();
    drop(node);
    let node = mako_runtime::node::RunningNode::start(cfg).unwrap();
    assert_eq!(node.store.log.history(None).unwrap().cutoff, expected);
    assert_eq!(
        node.store
            .log
            .snapshot_get(1, b"k", expected)
            .unwrap()
            .as_deref(),
        Some(&b"old"[..])
    );
}

#[test]
fn zero_window_waits_for_the_local_install_after_completion() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    {
        let (log, store) = start(root, true, false);
        append(&log, &store, b"k", Some(b"old"), 1, true);
        log.shutdown();
    }
    let mut cfg = config(root);
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    history.window = Some(wire::HistoryWindow::KeepAll);
    let node = mako_runtime::node::RunningNode::start(cfg).unwrap();
    let log = &node.store.log;
    // Use a retained participant directly, without the coordinator's permit.
    let (txn, mut worker) = append(log, &node.store, b"k", None, 5, false);
    complete(log, &txn);
    assert!(log.history(None).unwrap().oldest_unfinished.is_none());
    log.history(Some(wire::HistoryOptions {
        window: Some(wire::HistoryWindow::Seconds(0)),
        ..Default::default()
    }))
    .unwrap();
    let t = txn.commit_time.timestamp();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let status = log.history(None).unwrap();
        assert!(status.cutoff < t, "{status:?}");
        if status.held_by == wire::HistoryLimit::ActiveTransaction {
            break;
        }
        assert!(Instant::now() < until, "{status:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The status samples current reservations, so let a real collector tick
    // race the still-retained worker as well.
    std::thread::sleep(Duration::from_millis(1300));
    let blocked = log.history(None).unwrap();
    assert_eq!(blocked.held_by, wire::HistoryLimit::ActiveTransaction);
    assert!(blocked.cutoff < t);
    let mut participant = worker.resume_participant().unwrap();
    participant.install(t).unwrap();
    participant.finish(true).unwrap();
    while log.history(None).unwrap().cutoff <= t {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        log.snapshot_get(1, b"k", t).unwrap_err().code,
        wire::ErrorCode::SnapshotTooOld
    );
    // The authenticated retries still succeed even after the delete is gone.
    let exact = |value| Record::Prepare {
        transaction: txn.clone(),
        rows: vec![Row {
            table: 1,
            key: b"k".to_vec(),
            value,
            commit_time: txn.commit_time,
        }],
        receipt: None,
    };
    let saved = log.lookup(txn.id).unwrap().unwrap();
    assert_eq!(log.apply(&exact(None)).unwrap(), saved);
    complete(log, &txn);
    assert!(log.apply(&exact(Some(b"changed".to_vec()))).is_err());
    assert_eq!(log.lookup(txn.id).unwrap().unwrap(), saved);
}

#[cfg(feature = "test-hooks")]
#[test]
fn incoming_checkpoint_waits_for_a_former_leaders_delayed_install() {
    checkpoint_during_local_install(CheckpointCase::Advance);
}

#[cfg(feature = "test-hooks")]
#[test]
fn incoming_checkpoint_with_unchanged_cutoff_also_waits_for_install() {
    checkpoint_during_local_install(CheckpointCase::SameCutoff);
}

#[cfg(feature = "test-hooks")]
#[test]
fn stranded_checkpoint_replays_the_installed_image_before_serving_reads() {
    checkpoint_during_local_install(CheckpointCase::Stranded);
}

#[cfg(all(feature = "test-hooks", feature = "masstree-engine"))]
#[test]
fn masstree_checkpoint_drains_original_worker_and_removes_retired_heads() {
    checkpoint_during_local_install(CheckpointCase::Accelerated);
}

#[cfg(feature = "test-hooks")]
enum CheckpointCase {
    #[cfg(feature = "masstree-engine")]
    Accelerated,
    Advance,
    SameCutoff,
    Stranded,
}

#[cfg(feature = "test-hooks")]
fn checkpoint_during_local_install(case: CheckpointCase) {
    use raft_host::{Config, Peer, ProposalStatus};
    #[cfg(feature = "masstree-engine")]
    let accelerated = matches!(case, CheckpointCase::Accelerated);
    #[cfg(not(feature = "masstree-engine"))]
    let accelerated = false;
    let tmp = tempfile::tempdir().unwrap();
    let sockets = [(); 3].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let peers: Vec<_> = sockets
        .iter()
        .enumerate()
        .map(|(i, socket)| Peer {
            id: i as u16 + 1,
            address: socket.local_addr().unwrap().to_string(),
            endpoint: String::new(),
        })
        .collect();
    drop(sockets);
    let open = |peer: &Peer, create: bool| {
        let root = tmp.path().join(peer.id.to_string());
        if create {
            fs::create_dir(&root).unwrap();
        }
        let db = mako_storage_rocksdb::database(root.join("data"), 0, true).unwrap();
        let log = Log::new(Duration::from_secs(10)).unwrap();
        let backing = db.persistent().unwrap();
        #[cfg(feature = "masstree-engine")]
        let db = if accelerated {
            mako_storage_masstree::database().unwrap()
        } else {
            db
        };
        let store = Store::with_engine(0, false, log.clone(), db).unwrap();
        let mode = Mode::Raft(Config {
            group: 91,
            node: peer.id,
            directory: root.join("log"),
            create,
            listen: peer.address.clone(),
            peers: peers.clone(),
            ..Default::default()
        });
        let schema = config(&root).schema().unwrap();
        let identity = b"checkpoint test".to_vec();
        if accelerated {
            log.start_materialized(
                mode,
                &store,
                schema,
                identity,
                backing.clone(),
                Default::default(),
            )
            .unwrap();
        } else {
            log.start_engine(mode, &store, schema, identity).unwrap();
        }
        (log, store, backing)
    };
    let nodes: Vec<_> = peers.iter().map(|peer| open(peer, true)).collect();
    let until = Instant::now() + Duration::from_secs(45);
    let leader = |exclude| loop {
        for (i, (log, _, _)) in nodes.iter().enumerate() {
            let s = log.status().unwrap();
            assert!(s.failure.is_none(), "{s:?}");
            if i != exclude
                && s.is_leader
                && log
                    .host()
                    .unwrap()
                    .read_barrier(s.term, Duration::from_secs(3))
                    .is_ok()
            {
                return i;
            }
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    };
    let first = leader(usize::MAX);
    let (log, store, data) = &nodes[first];
    append(log, store, b"k", Some(b"old"), 1, true);
    if accelerated {
        append(log, store, b"retired", Some(b"stale"), 2, true);
    }
    let (txn, mut worker) = append(log, store, b"k", None, 5, false);
    complete(log, &txn);
    let time = txn.commit_time.timestamp();
    let old = log.host().unwrap();
    let before = old.status().applied;
    let pin = store.read_snapshot().unwrap();
    if accelerated {
        assert!(!store.database.votes_idle());
    } else {
        assert!(!data.history_idle());
    }
    // Force catch-up by image, not by the history command. The departing
    // leader has logged Complete but its affine worker still owns the vote.
    old.set_isolated(true);
    let next = leader(first);
    let successor = nodes[next].0.host().unwrap();
    if accelerated {
        // The old leader's cache contains a value for which the new
        // checkpoint will have neither a head nor a delete marker.
        // The former leader still owns this thread's Masstree worker.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                append(&nodes[next].0, &nodes[next].1, b"retired", None, 6, true);
            });
        });
    }
    let cutoff = if matches!(case, CheckpointCase::SameCutoff) {
        // The replacement can also advance through unrelated writes only.
        append(
            &nodes[next].0,
            &nodes[next].1,
            b"other",
            Some(b"new"),
            6,
            true,
        );
        MakoTimestamp::ZERO
    } else {
        let cutoff = MakoTimestamp::new(6, 0, 1).unwrap();
        let command = wire::encode(&(cutoff, wire::HistoryOptions::default())).unwrap();
        let command = [b"MAKO-HLC".as_slice(), command.as_slice()].concat();
        let proposal = successor.propose(successor.status().term, command).unwrap();
        assert_eq!(
            proposal.wait(Duration::from_secs(10)),
            ProposalStatus::Applied
        );
        cutoff
    };
    let saved = nodes[next].0.lookup(txn.id).unwrap().unwrap();
    assert_eq!(saved.decision, Some(Outcome::Commit));
    assert_eq!(
        saved.participant.as_ref().unwrap().outcome,
        Some(Outcome::Commit)
    );
    let cut = successor.checkpoint().unwrap();
    let expected = nodes[next].2.metadata().unwrap();
    assert!(expected
        .iter()
        .any(|(_, bytes)| *bytes == wire::encode(&saved).unwrap()));
    assert!(cut.index > before.index);
    old.set_isolated(false);
    while old.status().committed.index < cut.index {
        assert!(
            Instant::now() < until,
            "{:?} {:?}",
            old.status(),
            successor.status()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Raft has durable authority for the image. Its application callback
    // must yield the publication gate to this specific installation.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(old.status().applied, before);
    assert!(data.history_mark().0 < time);
    if matches!(case, CheckpointCase::Stranded) {
        let deadline = Instant::now() + Duration::from_secs(75);
        let failure = loop {
            if let Some(reason) = old.status().failure {
                break reason;
            }
            assert!(Instant::now() < deadline, "{:?}", old.status());
            assert_eq!(old.status().applied, before);
            assert!(data.history_mark().0 < time);
            std::thread::sleep(Duration::from_millis(100));
        };
        assert!(failure.contains("active row reservations"), "{failure}");
        assert!(log.health().is_err());
        assert_eq!(data.position().unwrap().index, before.index);
        assert!(data.history_mark().0 < time);
        assert_eq!(
            data.snapshot_get(1, b"k", time).unwrap().commit_time,
            txn.commit_time
        );
        for (log, _, _) in &nodes {
            log.shutdown();
        }
        drop((worker, pin, nodes));

        // No live peer to rescue the old voter. Recovery must honor the
        // incoming checkpoint durably recorded before the failed callback.
        let (log, _store, data) = open(&peers[first], false);
        assert_eq!(log.status().unwrap().checkpoint, cut);
        assert!(data.position().unwrap().index >= cut.index);
        assert_eq!(data.history_mark().0, cutoff);
        assert!(data.snapshot_get(1, b"k", cutoff).unwrap().value.is_none());
        assert_eq!(
            log.snapshot_get(1, b"k", time).unwrap_err().code,
            wire::ErrorCode::SnapshotTooOld
        );
        assert_eq!(data.metadata().unwrap(), expected);
        // An isolated voter has the committed data locally, but no
        // authority to answer the quorum-protected transaction lookup.
        assert_eq!(
            log.lookup(txn.id).unwrap_err().code,
            wire::ErrorCode::RouteChanged
        );
        log.health().unwrap();
        log.shutdown();
        return;
    }
    log.publish(txn.id, &mut || {
        let mut participant = worker.resume_participant().unwrap();
        participant.install(time).unwrap();
        participant.finish(true).unwrap();
        Ok(())
    })
    .unwrap();
    while old.status().checkpoint.index < cut.index {
        assert!(
            Instant::now() < until && old.status().failure.is_none(),
            "{:?}",
            old.status()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(old.status().checkpoint, cut);
    assert_eq!(data.history_mark().0, cutoff);
    if matches!(case, CheckpointCase::SameCutoff) {
        assert_eq!(log.snapshot_get(1, b"k", time).unwrap(), None);
        assert_eq!(
            log.snapshot_get(1, b"other", MakoTimestamp::new(6, 0, 1).unwrap())
                .unwrap(),
            Some(b"new".to_vec())
        );
    } else {
        assert_eq!(log.snapshot_get(1, b"k", cutoff).unwrap(), None);
        assert_eq!(
            log.snapshot_get(1, b"k", time).unwrap_err().code,
            wire::ErrorCode::SnapshotTooOld
        );
    }
    if accelerated {
        assert!(store.database.votes_idle());
        assert_eq!(log.snapshot_get(1, b"retired", cutoff).unwrap(), None);
        let table = store
            .table(wire::TableKey {
                table: 1,
                warehouse: 0,
            })
            .unwrap();
        let mut tx = worker.begin().unwrap();
        assert_eq!(tx.get(&table.tree, b"retired").unwrap(), None);
        assert_eq!(tx.get(&table.tree, b"k").unwrap(), None);
        tx.commit().unwrap();
    }
    assert!(pin.check().is_err());
    log.health().unwrap();
    for (log, _, _) in &nodes {
        log.shutdown();
    }
}

#[test]
fn ordered_cutoff_waits_for_a_former_leaders_delayed_install() {
    cutoff_during_local_install(false, false);
}

#[test]
fn ordered_cutoff_allows_a_slow_worker_past_five_seconds() {
    cutoff_during_local_install(false, true);
}

#[test]
fn stranded_reservation_requires_replay_of_the_same_committed_cutoff() {
    cutoff_during_local_install(true, false);
}

fn cutoff_during_local_install(stranded: bool, slow: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let (log, store) = start(tmp.path(), true, true);
    append(&log, &store, b"k", Some(b"old"), 1, true);
    let (txn, mut worker) = append(&log, &store, b"k", None, 5, false);
    complete(&log, &txn);
    let time = txn.commit_time.timestamp();
    assert!(log.history(None).unwrap().oldest_unfinished.is_none());

    // Feed the state machine a committed order directly, as if chosen by
    // a successor with no knowledge of this worker's original reservation.
    let cutoff = MakoTimestamp::new(6, 0, 1).unwrap();
    let record = wire::encode(&(cutoff, wire::HistoryOptions::default())).unwrap();
    let command = [b"MAKO-HLC".as_slice(), record.as_slice()].concat();
    let proposal = log
        .host()
        .unwrap()
        .propose(log.status().unwrap().term, command)
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !proposal.is_committed() {
        assert!(Instant::now() < until, "{:?}", proposal.status());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        proposal.wait(Duration::from_millis(200)),
        raft_host::ProposalStatus::Committed
    );
    assert!(log.history(None).unwrap().cutoff < time);
    if slow {
        assert_eq!(
            proposal.wait(Duration::from_secs(6)),
            raft_host::ProposalStatus::Committed
        );
        log.health().unwrap();
        assert!(log.history(None).unwrap().cutoff < time);
    }
    if stranded {
        // This holder cannot be released by any earlier log entry. The
        // host must stop before the cut and replay it during recovery.
        assert_eq!(
            proposal.wait(Duration::from_secs(47)),
            raft_host::ProposalStatus::Committed
        );
        assert!(log.history(None).unwrap().cutoff < time);
        let status = proposal.wait(Duration::from_secs(15));
        assert!(
            matches!(&status, raft_host::ProposalStatus::StorageFailed(why)
                if why.contains("active row reservations")),
            "{status:?}"
        );
        assert!(proposal.is_committed());
        assert!(log.health().is_err());
        let data = store.database.persistent().unwrap();
        assert!(data.history_mark().0 < time);
        assert_eq!(data.position().unwrap().index + 1, proposal.position.index);
        assert_eq!(
            data.snapshot_get(1, b"k", time).unwrap().commit_time,
            txn.commit_time
        );
    } else {
        log.publish(txn.id, &mut || {
            let mut participant = worker.resume_participant().unwrap();
            participant.install(time).unwrap();
            participant.finish(true).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            proposal.wait(Duration::from_secs(10)),
            raft_host::ProposalStatus::Applied
        );
        assert_eq!(log.history(None).unwrap().cutoff, cutoff);
        assert_eq!(log.snapshot_get(1, b"k", cutoff).unwrap(), None);
        assert_eq!(
            log.snapshot_get(1, b"k", time).unwrap_err().code,
            wire::ErrorCode::SnapshotTooOld
        );
    }
    log.shutdown();
    drop((worker, store, log));
    let (log, _store) = start(tmp.path(), false, true);
    let saved = log.lookup(txn.id).unwrap().unwrap();
    assert_eq!(saved.decision, Some(Outcome::Commit));
    assert_eq!(saved.participant.unwrap().outcome, Some(Outcome::Commit));
    assert_eq!(log.history(None).unwrap().cutoff, cutoff);
    assert_eq!(log.snapshot_get(1, b"k", cutoff).unwrap(), None);
    assert_eq!(
        log.snapshot_get(1, b"k", time).unwrap_err().code,
        wire::ErrorCode::SnapshotTooOld
    );
    log.shutdown();
}

#[test]
fn history_waits_for_an_idle_transaction_without_repeatedly_pausing_the_shard() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    {
        let (log, store) = start(root, true, false);
        append(&log, &store, b"k", Some(b"v"), 1, true);
        log.shutdown();
    }
    let mut cfg = config(root);
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    history.window = Some(wire::HistoryWindow::KeepAll);
    let node = mako_runtime::node::RunningNode::start(cfg).unwrap();
    let store = &node.store;
    let held = store.protect().unwrap();
    let before = store.epochs.enter().epoch();
    store
        .log
        .history(Some(wire::HistoryOptions {
            window: Some(wire::HistoryWindow::Seconds(0)),
            ..Default::default()
        }))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while store.epochs.enter().epoch() == before {
        assert!(Instant::now() < until, "collector did not try to drain");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Only the earlier admission blocks scheduling another drain. A second
    // permit must still be obtainable while that transaction remains idle.
    let next = store.protect().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(store.epochs.enter().epoch(), before + 1);
    let status = store.log.history(None).unwrap();
    assert_eq!(status.cutoff, MakoTimestamp::ZERO);
    assert_eq!(status.held_by, wire::HistoryLimit::ActiveTransaction);
    drop(held);
    drop(next);
    while store.log.history(None).unwrap().cutoff.is_zero() {
        assert!(Instant::now() < until, "collector did not resume");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn history_node(root: &Path) -> mako_runtime::node::RunningNode {
    let mut cfg = config(root);
    cfg.persistence.as_mut().unwrap().create = true;
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    history.window = Some(wire::HistoryWindow::KeepAll);
    mako_runtime::node::RunningNode::start(cfg).unwrap()
}

fn local_target() -> wire::Target {
    wire::Target {
        owner: 0,
        log_id: 1,
        access: wire::Access {
            table: wire::TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
    }
}

fn history_client(
    node: &mako_runtime::node::RunningNode,
    worker: u32,
) -> mako_runtime::client::Client {
    mako_runtime::client::Client::new(
        node.network.clone(),
        Default::default(),
        wire::Stream { node: 0, worker },
        0,
        Duration::from_secs(5),
    )
    .unwrap()
}

fn writer(node: &mako_runtime::node::RunningNode, value: &[u8]) {
    let mut worker = node.store.database.worker().unwrap();
    history_client(node, 1)
        .run(node.store.clone(), &mut worker, |tx| {
            tx.mutate(&local_target(), wire::Mutation::Put, b"k", value)
        })
        .unwrap();
}

fn wait_beyond(store: &Store, time: MakoTimestamp) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let status = store.log.history(None).unwrap();
        if status.cutoff > time {
            return;
        }
        assert!(Instant::now() < until, "history blocked: {status:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn first_history_tick_with_idle_transactions_does_not_pause_new_clients() {
    use mako_runtime::wire::*;
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    writer(&node, b"old");
    let held: Vec<_> = (0..8).map(|_| store.protect().unwrap()).collect();
    let mut client = history_client(&node, 2);
    let mut lane = store.database.worker().unwrap();
    client
        .begin(store.clone(), &mut lane)
        .unwrap()
        .abort()
        .unwrap();
    let before = store.epochs.enter().epoch();
    store
        .log
        .history(Some(HistoryOptions {
            window: Some(HistoryWindow::Seconds(0)),
            ..Default::default()
        }))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut measure = |epoch| {
        let mut longest = Duration::ZERO;
        while store.epochs.enter().epoch() == epoch {
            assert!(
                Instant::now() < deadline,
                "history poll did not observe active permits"
            );
            let start = Instant::now();
            let tx = client.begin(store.clone(), &mut lane).unwrap();
            longest = longest.max(start.elapsed());
            tx.abort().unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        eprintln!("epoch {epoch} longest admission {longest:?}");
        assert!(
            longest < Duration::from_secs(1),
            "admission stalled for {longest:?}"
        );
        assert_eq!(store.log.history(None).unwrap().cutoff, MakoTimestamp::ZERO);
    };
    measure(before);
    // More idle clients may arrive while the first wave drains. Replacing
    // them every poll must not make every new admission wait for seconds.
    let mut held = held;
    for _ in 0..7 {
        let next: Vec<_> = (0..8).map(|_| store.protect().unwrap()).collect();
        let again = store.epochs.enter().epoch();
        drop(held);
        measure(again);
        held = next;
    }
    drop(held);
    wait_beyond(store, MakoTimestamp::ZERO);
}

#[test]
fn failed_read_rollback_fences_only_the_stream_and_unknown_write_stays_protected() {
    check_failed_rollback(false);
}

#[test]
fn failed_rollback_before_the_first_vote_releases_only_readers() {
    check_failed_rollback(true);
}

fn check_failed_rollback(via_commit: bool) {
    use mako_runtime::{client::Client, rpc::RpcServer, wire::*};
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    writer(&node, b"old");
    // Lose the rollback reply after an explicit abort or a rejected lock.
    // The real local participant completes its abort in both cases.
    let server = RpcServer::start(&node.network, "127.0.0.1:0", |msg, respond| match msg {
        Message::OpenNumberedStream { id, .. } => {
            assert_ne!(id.token, [0; 2]);
            assert_eq!(id.attempt, 1);
            respond(Reply::OpenStream(Ok(500)));
        }
        Message::Transaction(request) if matches!(request.action, TransactionAction::Lock) => {
            respond(Reply::Error(Error::new(
                ErrorCode::Conflict,
                "rejected lock",
            )))
        }
        Message::Participant(request) => {
            let result = match request.action {
                Action::SnapshotGet { .. } | Action::Get { .. } => Ok(Value::Point {
                    value: Some(b"remote".to_vec()),
                    commit_time: CommitTime::ZERO,
                }),
                Action::Abort => Err(Error::new(ErrorCode::Transport, "lost rollback reply")),
                _ => panic!("unexpected action"),
            };
            respond(Reply::Participant(Response {
                identity: request.identity,
                result,
            }));
        }
        _ => panic!("unexpected message"),
    })
    .unwrap();
    let remote = Target {
        owner: 1,
        ..local_target()
    };
    for (worker, historical, write) in [(2, true, false), (3, false, false), (4, false, true)] {
        if historical && via_commit {
            continue; // Historical attempts always finish by rollback.
        }
        let mut client = Client::new(
            node.network.clone(),
            [(1, server.address().into())].into(),
            Stream { node: 0, worker },
            0,
            Duration::from_secs(5),
        )
        .unwrap();
        let mut lane = store.database.worker().unwrap();
        let lease = store.read_snapshot().unwrap();
        let at = lease.timestamp;
        let mut tx = client.begin(store.clone(), &mut lane).unwrap();
        if historical {
            tx.set_read_snapshot(lease.clone()).unwrap();
        }
        assert_eq!(
            tx.get(&local_target(), b"k").unwrap().as_deref(),
            Some(b"old".as_slice())
        );
        assert_eq!(tx.get(&remote, b"k").unwrap().unwrap(), b"remote");
        if write {
            tx.mutate(&local_target(), Mutation::Put, b"k", b"uncertain")
                .unwrap();
        }
        let err = if via_commit { tx.commit() } else { tx.abort() }.unwrap_err();
        if via_commit && !write {
            assert_eq!(err.code, ErrorCode::Transport);
            assert!(err.message.contains("try again"));
        } else {
            assert_eq!(err.code, ErrorCode::Unknown);
        }
        assert!(err.to_string().contains("lost rollback reply"));
        assert!(client.is_fenced());
        drop(lease);
        let cut = store.epochs.cut().unwrap();
        assert_eq!(store.epochs.drained(cut).unwrap(), !write);
        if !write {
            writer(&node, b"old");
            store
                .log
                .history(Some(HistoryOptions {
                    window: Some(HistoryWindow::Seconds(0)),
                    ..Default::default()
                }))
                .unwrap();
            wait_beyond(store, at);
        }
    }
}

#[test]
fn runtime_attempt_cannot_keep_reading_or_block_cleanup_past_lease_expiry() {
    use mako_runtime::wire::*;
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    writer(&node, b"old");
    store
        .log
        .history(Some(HistoryOptions {
            max_snapshot_age_seconds: Some(1),
            ..Default::default()
        }))
        .unwrap();
    let lease = store.read_snapshot().unwrap();
    let mut reader = history_client(&node, 2);
    let mut lane = store.database.worker().unwrap();
    let mut tx = reader.begin(store.clone(), &mut lane).unwrap();
    tx.set_read_snapshot(lease.clone()).unwrap();
    assert_eq!(tx.get(&local_target(), b"k").unwrap().unwrap(), b"old");
    writer(&node, b"new");
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(lease.check().unwrap_err().code, ErrorCode::SnapshotTooOld);
    assert_eq!(
        tx.get(&local_target(), b"k").unwrap_err().code,
        ErrorCode::SnapshotTooOld
    );
    store
        .log
        .history(Some(HistoryOptions {
            window: Some(HistoryWindow::Seconds(0)),
            ..Default::default()
        }))
        .unwrap();
    wait_beyond(store, lease.timestamp);
    tx.abort().unwrap();
}

#[test]
fn a_bound_idle_runtime_attempt_neither_renews_nor_holds_cleanup_past_expiry() {
    use mako_runtime::wire::*;
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    writer(&node, b"old");
    let lease = store.read_snapshot().unwrap();
    let time = lease.timestamp;
    let mut reader = history_client(&node, 2);
    let mut lane = store.database.worker().unwrap();
    let mut tx = reader.begin(store.clone(), &mut lane).unwrap();
    tx.set_read_snapshot(lease.clone()).unwrap();
    tx.set_read_snapshot(lease).unwrap();
    // Equal times do not make a later registration the same handle.
    let other = store.read_snapshot_at(time).unwrap();
    assert_eq!(
        tx.set_read_snapshot(other).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(
        tx.mutate(&local_target(), Mutation::Put, b"k", b"x")
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    writer(&node, b"new");
    assert_eq!(store.log.history(None).unwrap().oldest_snapshot, Some(time));
    std::thread::sleep(Duration::from_millis(1100));
    // Shorten the age while this transaction has yet to issue its first
    // historical action. Neither the caller nor an idle timeout releases it.
    store
        .log
        .history(Some(HistoryOptions {
            window: Some(HistoryWindow::Seconds(0)),
            max_snapshot_age_seconds: Some(1),
        }))
        .unwrap();
    store
        .log
        .history(Some(HistoryOptions {
            max_snapshot_age_seconds: Some(7200),
            ..Default::default()
        }))
        .unwrap();
    wait_beyond(store, time);
    assert_eq!(store.log.history(None).unwrap().open_snapshots, 0);
    // Releasing only the logical epoch leaves a native sequence snapshot
    // on the RocksDB participant, still pinning physical versions.
    assert_eq!(
        store.log.storage_property("rocksdb.num-snapshots").unwrap(),
        Some(0)
    );
    assert_eq!(
        tx.scan_routed_page(
            &node.schema,
            local_target().access.table,
            Bound::Unbounded,
            Bound::Unbounded,
            false
        )
        .unwrap_err()
        .code,
        ErrorCode::SnapshotTooOld
    );
    tx.abort().unwrap();
}

#[test]
fn historical_begin_checks_the_owner_and_expires_while_the_handle_is_idle() {
    use mako_runtime::wire::*;
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    let mut client = history_client(&node, 2);
    let mut lane = store.database.worker().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (foreign, different) = start(other.path(), true, false);
    let bad = client.begin_snapshot(store.clone(), &mut lane, different.read_snapshot().unwrap());
    assert!(matches!(bad, Err(ref e) if e.code == ErrorCode::Invalid));
    drop(bad);
    foreign.shutdown();

    writer(&node, b"old");
    let pin = store.read_snapshot().unwrap();
    let at = pin.timestamp;
    let mut tx = client
        .begin_snapshot(store.clone(), &mut lane, pin)
        .unwrap();
    assert_eq!(
        store.log.storage_property("rocksdb.num-snapshots").unwrap(),
        Some(0)
    );
    writer(&node, b"new");
    assert_eq!(tx.get(&local_target(), b"k").unwrap().unwrap(), b"old");
    assert_eq!(store.log.history(None).unwrap().oldest_snapshot, Some(at));
    std::thread::sleep(Duration::from_millis(1100));
    store
        .log
        .history(Some(HistoryOptions {
            window: Some(HistoryWindow::Seconds(0)),
            max_snapshot_age_seconds: Some(1),
        }))
        .unwrap();
    wait_beyond(store, at);
    assert_eq!(
        tx.get(&local_target(), b"k").unwrap_err().code,
        ErrorCode::SnapshotTooOld
    );
    tx.abort().unwrap();
    assert!(!client.is_fenced());
}

#[test]
fn runtime_snapshot_rechecks_lease_on_receiving_a_slow_reply() {
    use mako_runtime::{client::Client, rpc::RpcServer, wire::*};
    let tmp = tempfile::tempdir().unwrap();
    let node = history_node(tmp.path());
    let store = &node.store;
    store
        .log
        .history(Some(HistoryOptions {
            max_snapshot_age_seconds: Some(1),
            ..Default::default()
        }))
        .unwrap();
    let server = RpcServer::start(&node.network, "127.0.0.1:0", |msg, respond| match msg {
        Message::OpenNumberedStream { id, .. } => {
            assert_ne!(id.token, [0; 2]);
            assert_eq!(id.attempt, 1);
            respond(Reply::OpenStream(Ok(500)));
        }
        Message::Participant(request) => {
            let result = match request.action {
                Action::SnapshotGet { .. } => {
                    std::thread::sleep(Duration::from_millis(1100));
                    Ok(Value::Point {
                        value: Some(b"stale".to_vec()),
                        commit_time: CommitTime::ZERO,
                    })
                }
                Action::Abort => Ok(Value::Done),
                _ => panic!("unexpected action"),
            };
            respond(Reply::Participant(Response {
                identity: request.identity,
                result,
            }));
        }
        _ => panic!("unexpected message"),
    })
    .unwrap();
    let mut reader = Client::new(
        node.network.clone(),
        [(1, server.address().into())].into(),
        Stream { node: 0, worker: 2 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut lane = store.database.worker().unwrap();
    let mut tx = reader.begin(store.clone(), &mut lane).unwrap();
    tx.set_read_snapshot(store.read_snapshot().unwrap())
        .unwrap();
    assert_eq!(
        tx.get(
            &Target {
                owner: 1,
                ..local_target()
            },
            b"k"
        )
        .unwrap_err()
        .code,
        ErrorCode::SnapshotTooOld
    );
    tx.abort().unwrap();
}
