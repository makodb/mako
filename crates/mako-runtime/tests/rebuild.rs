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
};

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
    let status = log.replica_status(0);
    assert!(status.healthy && status.leader);
    Transaction {
        version: VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 1,
            incarnation: 23,
            attempt: id,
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
    let transaction = transaction(log, id);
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
    log::rebuild(&c, &token, directory).unwrap();
    let (log, _store) = start(root, false, true);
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

#[test]
fn ordered_cutoff_waits_for_a_former_leaders_delayed_install() {
    cutoff_during_local_install(false);
}

#[test]
fn stranded_reservation_requires_replay_of_the_same_committed_cutoff() {
    cutoff_during_local_install(true);
}

fn cutoff_during_local_install(stranded: bool) {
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
    if stranded {
        // This holder cannot be released by any earlier log entry. The
        // host must stop before the cut and replay it during recovery.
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
