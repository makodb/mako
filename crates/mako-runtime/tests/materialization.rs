#![cfg(all(feature = "replication", feature = "rocksdb-engine"))]
use mako_runtime::{
    client::Client,
    log::{Log, MaterializationOptions, Mode},
    migration::{Kind, Schema, TableSpec},
    redo::Row,
    rpc::Network,
    storage::Store,
    wire::*,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::journal::{
    Journal, Member, Outcome, Record, Transaction, TransactionId, VERSION,
};
const TABLES: [u64; 3] = [1, 2, 3];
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
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}
// Creation, crash recovery and both engine profiles describe the same tables,
// even where the first process has opened only the first table so far.
fn fixture_schema() -> Arc<Schema> {
    Schema::new(
        TABLES
            .map(|id| TableSpec {
                id,
                name: format!("rows{id}"),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            })
            .into(),
        1,
        0,
    )
    .unwrap()
}
fn start(
    root: &Path,
    create: bool,
    masstree: bool,
    raft: bool,
    limits: MaterializationOptions,
) -> (Arc<Log<Mode>>, Arc<Store>) {
    start_with(root, create, masstree, raft, limits, |_| ())
}
fn start_with(
    root: &Path,
    create: bool,
    masstree: bool,
    raft: bool,
    limits: MaterializationOptions,
    preload: impl FnOnce(&Store),
) -> (Arc<Log<Mode>>, Arc<Store>) {
    try_start(
        root,
        root.join("log"),
        create,
        masstree,
        raft,
        limits,
        preload,
    )
    .unwrap()
}

fn try_start(
    root: &Path,
    directory: std::path::PathBuf,
    create: bool,
    masstree: bool,
    raft: bool,
    limits: MaterializationOptions,
    preload: impl FnOnce(&Store),
) -> Result<(Arc<Log<Mode>>, Arc<Store>)> {
    let schema = fixture_schema();
    let log = Log::new(Duration::from_secs(5)).unwrap();
    let database = if masstree {
        mako_storage_masstree::database().unwrap()
    } else {
        mako_storage_rocksdb::database(root.join("data"), 0, true).unwrap()
    };
    let backing = database
        .persistent()
        .unwrap_or_else(|| mako_storage_rocksdb::backing(root.join("data"), 0, true).unwrap());
    let store = Store::with_engine(0, false, log.clone(), database).unwrap();
    {
        let mut worker = store.database.worker().unwrap();
        for (id, log_id) in TABLES.into_iter().zip(1..) {
            let table = TableKey {
                table: id,
                warehouse: 0,
            };
            store.open(&mut worker, table, log_id).unwrap();
        }
    }
    preload(&store);
    let config = if raft {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap().to_string();
        drop(socket);
        Mode::Raft(raft_host::Config {
            group: 77,
            node: 7,
            listen: address.clone(),
            peers: vec![raft_host::Peer { id: 7, address, endpoint: String::new() }],
            directory,
            create,
            sync_writes: true,
            ..Default::default()
        })
    } else {
        Mode::Local(raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 77,
            directory,
            create,
            sync_writes: true,
        })
    };
    log.start_materialized(
        config,
        &store,
        schema,
        b"shared image".to_vec(),
        backing,
        limits,
    )?;
    wait(|| log.status().unwrap().is_leader);
    Ok((log, store))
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
    let mut client = client();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match client.run(store.clone(), &mut worker, |tx| tx.get(&target(), key)) {
            Ok(value) => return value,
            // A restored prepared writer can finish concurrently with this
            // reader. Only a definite OCC abort permits a new attempt.
            Err(error) if error.code == ErrorCode::Conflict && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("read {key:?}: {error:?}"),
        }
    }
}
fn deferred() -> MaterializationOptions {
    MaterializationOptions {
        records: 4096,
        interval: Duration::from_secs(3600),
        ..Default::default()
    }
}
fn prepared() -> Transaction {
    raw(2)
}
/// A transaction that uses the journal directly, at a time far below the clock.
fn raw(time: u64) -> Transaction {
    Transaction {
        version: VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 9,
            incarnation: 321,
            attempt: time,
            token: [0; 2],
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(time, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            lease: 1,
            endpoints: vec!["127.0.0.1:1".into()],
        }],
    }
}
type Writes<'a> = &'a [(u16, &'a [u8], Option<&'a [u8]>)];
/// Lock and validate rows in the engine that owns them. A thread has one
/// Masstree worker at a time, also for the client helpers above.
fn lock<'a>(
    store: &Store,
    worker: &'a mut mako_storage_api::Worker,
    writes: Writes<'_>,
) -> mako_storage_api::Participant<'a> {
    let tables = store.tables();
    let mut participant = worker.begin_participant(0).unwrap();
    for (id, key, value) in writes {
        let (_, table) = tables.iter().find(|(_, t)| t.log_id == *id).unwrap();
        let mutation = if value.is_some() {
            mako_storage_api::Mutation::Put
        } else {
            mako_storage_api::Mutation::Remove
        };
        assert!(participant
            .mutate(
                &table.tree,
                *id,
                mutation,
                key,
                value.unwrap_or_default(),
                false
            )
            .unwrap());
    }
    participant.lock().unwrap();
    participant.validate().unwrap();
    participant
}
fn vote(transaction: &Transaction, rows: Vec<Row>) -> Record {
    Record::Prepare {
        transaction: transaction.clone(),
        rows,
        receipt: None,
    }
}
fn decide(transaction: &Transaction, outcome: Outcome) -> Record {
    Record::Decide {
        transaction: transaction.clone(),
        outcome,
    }
}
/// Save a Prepare from a live participant, which keeps its locks in `worker`.
fn prepare(
    log: &Arc<Log<Mode>>,
    store: &Store,
    worker: &mut mako_storage_api::Worker,
    transaction: &Transaction,
    writes: Writes<'_>,
) -> Record {
    let mut participant = lock(store, worker, writes);
    log.apply(&Record::Begin(transaction.clone())).unwrap();
    let rows = participant
        .prepared_rows_for(transaction.id, transaction.commit_time)
        .unwrap();
    let record = vote(transaction, rows);
    log.apply(&record).unwrap();
    participant.retain();
    record
}
/// Commit through the journal without a client.
fn commit(
    log: &Arc<Log<Mode>>,
    store: &Store,
    transaction: &Transaction,
    writes: Writes<'_>,
) -> Record {
    let mut worker = store.database.worker().unwrap();
    let record = prepare(log, store, &mut worker, transaction, writes);
    log.apply(&decide(transaction, Outcome::Commit)).unwrap();
    log.apply(&Record::Complete {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    })
    .unwrap();
    let mut participant = worker.resume_participant().unwrap();
    participant
        .install(transaction.commit_time.timestamp())
        .unwrap();
    participant.finish(true).unwrap();
    record
}
fn stop(log: Arc<Log<Mode>>, store: Arc<Store>) {
    store.shutdown();
    log.shutdown();
}
#[test]
fn materialization_crash_fixture() {
    let Ok(root) = std::env::var("MAKO_MATERIALIZATION_CRASH") else {
        return;
    };
    let raft = std::env::var("MAKO_MATERIALIZATION_RAFT").unwrap() == "true";
    let (log, store) = start(Path::new(&root), true, true, raft, deferred());
    put(&store, b"key", b"base");
    put(&store, b"gone", b"old");
    std::fs::write(
        Path::new(&root).join("history-boundary"),
        store.read_snapshot().unwrap().timestamp.to_be_bytes(),
    )
    .unwrap();
    let cut = log.checkpoint().unwrap();
    assert_eq!(log.materialized_position().unwrap(), cut);
    put(&store, b"key", b"suffix");
    let mut worker = store.database.worker().unwrap();
    client()
        .run(store.clone(), &mut worker, |tx| {
            tx.mutate(&target(), Mutation::Remove, b"gone", b"")
                .map(|_| ())
        })
        .unwrap();
    // A first vote needs the locked rows, also when Masstree owns them.
    prepare(
        &log,
        &store,
        &mut worker,
        &prepared(),
        &[(1, b"prepared", Some(b"invisible"))],
    );
    log.apply(&decide(&prepared(), Outcome::Commit)).unwrap();
    assert_eq!(log.materialized_position().unwrap(), cut);
    assert!(log.status().unwrap().applied.index > cut.index);
    // The parent kills this process after all persistence assertions passed.
    // process::exit would run C++ atexit destructors concurrently with RocksDB
    // background threads, which is neither orderly shutdown nor a crash.
    let root = Path::new(&root);
    std::fs::write(root.join("crash-ready.tmp"), b"ready").unwrap();
    std::fs::rename(root.join("crash-ready.tmp"), root.join("crash-ready")).unwrap();
    loop {
        std::thread::park();
    }
}
fn crash_switch(raft: bool, masstree: bool) {
    let root = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["materialization_crash_fixture", "--exact", "--nocapture"])
        .env("MAKO_MATERIALIZATION_CRASH", root.path())
        .env("MAKO_MATERIALIZATION_RAFT", raft.to_string())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !root.path().join("crash-ready").is_file() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "crash fixture exited before its persistence assertions"
        );
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("crash fixture did not reach the kill point");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(child.wait().unwrap().signal(), Some(9));
    let (log, store) = start(root.path(), false, masstree, raft, deferred());
    assert!(log.lookup(prepared().id).unwrap().unwrap().unresolved());
    {
        let mut worker = store.database.worker().unwrap();
        let table = store.table(target().access.table).unwrap();
        assert!(!worker
            .checkpoint_page(&table.tree, None, 256)
            .unwrap()
            .rows
            .iter()
            .any(|row| row.key == b"prepared" && row.value.is_some()));
    }
    let bytes = std::fs::read(root.path().join("history-boundary")).unwrap();
    let at = MakoTimestamp::from_be_bytes(bytes.try_into().unwrap()).unwrap();
    assert_eq!(
        store.log.snapshot_get(1, b"key", at).unwrap(),
        Some(b"base".to_vec())
    );
    assert_eq!(
        store.log.snapshot_get(1, b"gone", at).unwrap(),
        Some(b"old".to_vec())
    );
    assert_eq!(store.log.snapshot_get(1, b"prepared", at).unwrap(), None);
    assert_eq!(get(&store, b"key").as_deref(), Some(b"suffix".as_slice()));
    assert_eq!(get(&store, b"gone"), None);
    assert_eq!(
        get(&store, b"prepared").as_deref(),
        Some(b"invisible".as_slice())
    );
    assert_eq!(
        log.lookup(prepared().id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    put(&store, b"after", b"switch");
    log.flush().unwrap();
    assert_eq!(
        log.materialized_position().unwrap(),
        log.status().unwrap().applied
    );
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
    let (log, store) = start(root.path(), false, !masstree, raft, deferred());
    assert_eq!(get(&store, b"after").as_deref(), Some(b"switch".as_slice()));
    assert_eq!(get(&store, b"gone"), None);
    assert_eq!(
        log.lookup(prepared().id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    assert_eq!(
        get(&store, b"prepared").as_deref(),
        Some(b"invisible".as_slice())
    );
    store.shutdown();
    log.shutdown();
}
#[test]
fn local_crash_recovers_log_gap_and_switches_to_direct_rocks() {
    crash_switch(false, false);
}
#[test]
fn local_crash_recovers_log_gap_in_masstree() {
    crash_switch(false, true);
}
#[test]
fn raft_crash_recovers_log_gap_and_switches_to_direct_rocks() {
    crash_switch(true, false);
}
#[test]
fn raft_crash_recovers_log_gap_in_masstree() {
    crash_switch(true, true);
}
#[test]
fn timer_and_shutdown_materialize_committed_rows() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(
        root.path(),
        true,
        true,
        false,
        MaterializationOptions {
            interval: Duration::from_millis(20),
            ..deferred()
        },
    );
    put(&store, b"timer", b"saved");
    let applied = log.status().unwrap().applied;
    wait(|| log.materialized_position().unwrap() == applied);
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
    let (log, store) = start(root.path(), false, true, false, deferred());
    put(&store, b"shutdown", b"saved");
    assert!(log.materialized_position().unwrap().index < log.status().unwrap().applied.index);
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
    let backing = mako_storage_rocksdb::backing(root.path().join("data"), 0, true).unwrap();
    assert!(backing
        .page(1, None, 256)
        .unwrap()
        .rows
        .iter()
        .any(|r| r.key == b"shutdown" && r.value.as_deref() == Some(b"saved")));
}
#[test]
fn record_limit_flushes_and_keeps_later_effects_buffered() {
    let root = tempfile::tempdir().unwrap();
    let limits = MaterializationOptions {
        records: 2,
        ..deferred()
    };
    let (log, store) = start(root.path(), true, true, false, limits);
    for n in 0..5 {
        let mut tx = prepared();
        tx.id.attempt = n + 1;
        log.apply(&Record::Begin(tx)).unwrap();
        let applied = log.status().unwrap().applied.index;
        let durable = log.materialized_position().unwrap().index;
        assert!(applied - durable < 2);
    }
    store.shutdown();
    log.shutdown();
}

#[cfg(feature = "test-hooks")]
fn failed_materialization(fault: sto_rocksdb::ApplyFault) {
    let root = tempfile::tempdir().unwrap();
    let data = mako_storage_rocksdb::database(root.path().join("data"), 0, true).unwrap();
    let native = data
        .as_any()
        .downcast_ref::<Arc<sto_rocksdb::Database>>()
        .unwrap()
        .clone();
    let log = Log::<Mode>::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_masstree::database().unwrap(),
    )
    .unwrap();
    let schema = fixture_schema();
    {
        let mut worker = store.database.worker().unwrap();
        store.open(&mut worker, target().access.table, 1).unwrap();
    }
    log.start_materialized(
        Mode::Local(raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 77,
            directory: root.path().join("log"),
            create: true,
            sync_writes: true,
        }),
        &store,
        schema,
        b"shared image".to_vec(),
        data.persistent().unwrap(),
        deferred(),
    )
    .unwrap();
    put(&store, b"saved", b"committed");
    assert!(log.materialized_position().unwrap().index < log.status().unwrap().applied.index);
    native.inject_apply_fault(fault);
    assert!(log.flush().is_err());
    assert!(log.health().is_err());
    assert!(store.protect().is_err());
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
    drop(native);
    drop(data);
    let (log, store) = start(root.path(), false, false, false, deferred());
    assert_eq!(
        get(&store, b"saved").as_deref(),
        Some(b"committed".as_slice())
    );
    store.shutdown();
    log.shutdown();
}
#[cfg(feature = "test-hooks")]
#[test]
fn failed_batch_fences_admission_and_replays_the_committed_gap() {
    failed_materialization(sto_rocksdb::ApplyFault::BeforeBatch);
}
#[cfg(feature = "test-hooks")]
#[test]
fn uncertain_batch_fences_admission_and_recovers_without_redeciding() {
    failed_materialization(sto_rocksdb::ApplyFault::AfterBatch);
}
#[test]
fn byte_and_row_limits_flush_large_single_effects() {
    for limits in [
        MaterializationOptions {
            bytes: 1,
            ..deferred()
        },
        MaterializationOptions {
            rows: 1,
            ..deferred()
        },
    ] {
        let root = tempfile::tempdir().unwrap();
        let (log, store) = start(root.path(), true, true, false, limits);
        put(&store, b"single", b"bounded");
        assert_eq!(
            log.materialized_position().unwrap(),
            log.status().unwrap().applied
        );
        store.shutdown();
        log.shutdown();
    }
}

#[test]
fn bootstrap_rows_materialize_across_multiple_bounded_pages() {
    let root = tempfile::tempdir().unwrap();
    let log = Log::<Mode>::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_masstree::database().unwrap(),
    )
    .unwrap();
    let schema = fixture_schema();
    let key = |n: u32| {
        // This fixture starts in Masstree, whose keys remain capped at 1 KiB
        // even though the common wire contract permits larger RocksDB keys.
        let mut key = vec![0; 1024];
        key[..4].copy_from_slice(&n.to_be_bytes());
        key
    };
    let value = vec![7; u16::MAX as usize];
    {
        let mut worker = store.database.worker().unwrap();
        let table = store.open(&mut worker, target().access.table, 1).unwrap();
        for begin in (0..300u32).step_by(20) {
            let mut transaction = worker.begin().unwrap();
            for n in begin..begin + 20 {
                transaction.put(&table.tree, &key(n), &value).unwrap();
            }
            transaction.commit().unwrap();
        }
    }
    let backing = mako_storage_rocksdb::backing(root.path().join("data"), 0, true).unwrap();
    log.start_materialized(
        Mode::Local(raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 77,
            directory: root.path().join("log"),
            create: true,
            sync_writes: true,
        }),
        &store,
        schema,
        b"shared image".to_vec(),
        backing,
        deferred(),
    )
    .unwrap();
    store.shutdown();
    log.shutdown();
    drop(store);
    drop(log);
    let (log, store) = start(root.path(), false, false, false, deferred());
    assert_eq!(store.table(target().access.table).unwrap().tree.len(), 300);
    for n in [0, 127, 128, 255, 256, 299] {
        assert_eq!(get(&store, &key(n)), Some(value.clone()));
    }
    store.shutdown();
    log.shutdown();
}

#[test]
fn accelerated_history_reads_and_cutoff_drain_pending_batches_in_order() {
    let root = tempfile::tempdir().unwrap();
    let (log, store) = start(root.path(), true, true, true, deferred());
    let time = |n| raw(n).commit_time.timestamp();
    let gap = || {
        assert!(log.materialized_position().unwrap().index < log.status().unwrap().applied.index);
    };
    commit(&log, &store, &raw(10), &[(1, b"k", Some(b"ten"))]);
    commit(&log, &store, &raw(20), &[(1, b"k", Some(b"twenty"))]);
    gap();
    assert_eq!(
        store.log.snapshot_get(1, b"k", time(15)).unwrap().unwrap(),
        b"ten"
    );
    assert_eq!(
        log.materialized_position().unwrap(),
        log.status().unwrap().applied
    );
    commit(&log, &store, &raw(30), &[(1, b"k", None)]);
    gap();
    let rows = store
        .log
        .snapshot_scan(1, Bound::Unbounded, Bound::Unbounded, true, 1, time(25))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, b"twenty");
    assert_eq!(rows[0].commit_time, raw(20).commit_time);
    assert_eq!(
        log.materialized_position().unwrap(),
        log.status().unwrap().applied
    );
    commit(&log, &store, &raw(40), &[(1, b"k", Some(b"forty"))]);
    gap();
    // A follower can receive the ordered advance before its timer flushes.
    let payload = encode(&(time(35), HistoryOptions::default())).unwrap();
    let command = [b"MAKO-HLC".as_slice(), payload.as_slice()].concat();
    let proposal = log
        .host()
        .unwrap()
        .propose(log.status().unwrap().term, command)
        .unwrap();
    assert_eq!(
        proposal.wait(Duration::from_secs(10)),
        raft_host::ProposalStatus::Applied
    );
    assert_eq!(log.materialized_position().unwrap(), proposal.position);
    assert_eq!(store.log.snapshot_get(1, b"k", time(35)).unwrap(), None);
    assert_eq!(
        store.log.snapshot_get(1, b"k", time(40)).unwrap().unwrap(),
        b"forty"
    );
    log.checkpoint().unwrap();
    stop(log, store);
    for masstree in [true, false] {
        let (log, store) = start(root.path(), false, masstree, true, deferred());
        assert_eq!(store.log.history(None).unwrap().cutoff, time(35));
        assert_eq!(
            store.log.snapshot_get(1, b"k", time(25)).unwrap_err().code,
            ErrorCode::SnapshotTooOld
        );
        assert_eq!(store.log.snapshot_get(1, b"k", time(35)).unwrap(), None);
        assert_eq!(get(&store, b"k").unwrap(), b"forty");
        stop(log, store);
    }
}

#[test]
fn accelerated_first_vote_needs_live_locks_and_the_newest_time() {
    for flushed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (log, store) = start(root.path(), true, true, false, deferred());
        commit(&log, &store, &raw(10), &[(1, b"k", Some(b"old"))]);
        commit(&log, &store, &raw(30), &[(1, b"k", None)]);
        if flushed {
            log.flush().unwrap();
        }
        assert_eq!(
            log.materialized_position().unwrap() == log.status().unwrap().applied,
            flushed
        );
        let row = |tx: &Transaction, value: &[u8]| Row {
            table: 1,
            key: b"k".to_vec(),
            value: Some(value.to_vec()),
            commit_time: tx.commit_time,
        };
        let refuse = |tx: &Transaction, value: &[u8]| {
            let before = log.status().unwrap().applied;
            let error = log.apply(&vote(tx, vec![row(tx, value)])).unwrap_err();
            assert_eq!(error.code, ErrorCode::Conflict, "{error}");
            assert_eq!(log.status().unwrap().applied, before);
            assert!(log.lookup(tx.id).unwrap().unwrap().participant.is_none());
        };

        // Below the delete at 30, which RocksDB may not have yet.
        let stale = raw(20);
        log.apply(&Record::Begin(stale.clone())).unwrap();
        refuse(&stale, b"new");
        let mut worker = store.database.worker().unwrap();
        let mut participant = lock(&store, &mut worker, &[(1, b"k", Some(b"new"))]);
        assert_eq!(
            participant
                .prepared_rows_for(stale.id, stale.commit_time)
                .unwrap_err()
                .kind,
            mako_storage_api::ErrorKind::InvalidUse
        );
        refuse(&stale, b"new");
        drop(participant);
        log.apply(&decide(&stale, Outcome::Abort)).unwrap();

        // Only the locked rows of this very transaction can vote.
        let next = raw(31);
        log.apply(&Record::Begin(next.clone())).unwrap();
        let mut participant = lock(&store, &mut worker, &[(1, b"k", Some(b"new"))]);
        refuse(&next, b"new");
        let rows = participant
            .prepared_rows_for(next.id, next.commit_time)
            .unwrap();
        assert_eq!(rows, [row(&next, b"new")]);
        refuse(&next, b"forged");
        drop(participant);
        refuse(&next, b"new");
        log.apply(&decide(&next, Outcome::Abort)).unwrap();
        drop(worker);
        let last = raw(32);
        let exact = commit(&log, &store, &last, &[(1, b"k", Some(b"new"))]);

        // The saved receipt answers a retry when no lock is left.
        let saved = log.lookup(last.id).unwrap().unwrap();
        assert_eq!(log.apply(&exact).unwrap(), saved);
        stop(log, store);
        let (log, store) = start(root.path(), false, true, false, deferred());
        assert_eq!(log.apply(&exact).unwrap(), saved);
        assert_eq!(get(&store, b"k").as_deref(), Some(&b"new"[..]));
        stop(log, store);
    }
}

#[test]
fn a_saved_unfinished_transaction_keeps_its_rows_after_restart() {
    for (masstree, raft, outcome) in [
        (false, false, Some(Outcome::Commit)),
        (false, true, None),
        (true, false, None),
        (true, true, Some(Outcome::Commit)),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (log, store) = start(root.path(), true, masstree, raft, deferred());
        let (first, second) = (raw(10), raw(20));
        let writes: Writes<'_> = &[(1, b"k", Some(b"first")), (2, b"k", Some(b"other"))];
        let mut worker = store.database.worker().unwrap();
        let exact = prepare(&log, &store, &mut worker, &first, writes);
        drop(worker);
        if let Some(outcome) = outcome {
            log.apply(&decide(&first, outcome)).unwrap();
        }
        stop(log, store);

        // Nothing has restored the saved locks, so the engine alone would let
        // a second transaction vote at a newer time.
        let (log, store) = start(root.path(), false, masstree, raft, deferred());
        let mut worker = store.database.worker().unwrap();
        log.apply(&Record::Begin(second.clone())).unwrap();
        let writes: Writes<'_> = &[(1, b"free", Some(b"x")), (1, b"k", Some(b"second"))];
        let mut participant = lock(&store, &mut worker, writes);
        let rows = participant
            .prepared_rows_for(second.id, second.commit_time)
            .unwrap();
        let before = log.status().unwrap().applied;
        let error = log.apply(&vote(&second, rows)).unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict, "{error}");
        assert_eq!(log.status().unwrap().applied, before);
        participant.finish(false).unwrap();
        drop(worker);
        log.apply(&decide(&second, Outcome::Abort)).unwrap();
        // Retrying the saved vote is not a first vote. Other rows are free.
        assert!(log.apply(&exact).unwrap().unresolved());
        commit(&log, &store, &raw(21), &[(3, b"k", Some(b"free"))]);

        // Recovery finishes the first transaction and then lets the row go.
        let committed = outcome == Some(Outcome::Commit);
        assert_eq!(
            get(&store, b"k").as_deref(),
            committed.then_some(&b"first"[..])
        );
        let saved = log.lookup(first.id).unwrap().unwrap();
        assert!(!saved.unresolved());
        assert_eq!(saved.decision, Some(outcome.unwrap_or(Outcome::Abort)));
        commit(&log, &store, &raw(22), &[(1, b"k", Some(b"third"))]);
        assert_eq!(get(&store, b"k").as_deref(), Some(&b"third"[..]));
        stop(log, store);
    }
}

#[test]
fn either_engine_finishes_the_others_decided_rows() {
    let writes: Writes<'_> = &[
        (3, b"b", Some(b"1")),
        (1, b"z", Some(b"2")),
        (3, b"a", Some(b"3")),
        (2, b"gone", None),
        (1, b"a", Some(b"4")),
    ];
    let sorted: &[(u16, &[u8])] = &[(1, b"a"), (1, b"z"), (2, b"gone"), (3, b"a"), (3, b"b")];
    let mut saved = Vec::new();
    for masstree in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (log, store) = start(root.path(), true, masstree, false, deferred());
        commit(&log, &store, &raw(5), &[(2, b"gone", Some(b"old"))]);
        let transaction = raw(10);
        let mut worker = store.database.worker().unwrap();
        let record = prepare(&log, &store, &mut worker, &transaction, writes);
        drop(worker);
        log.apply(&decide(&transaction, Outcome::Commit)).unwrap();
        let Record::Prepare { rows, .. } = &record else {
            unreachable!();
        };
        let order: Vec<_> = rows.iter().map(|r| (r.table, r.key.as_slice())).collect();
        assert_eq!(order, sorted);
        saved.push(rows.clone());
        stop(log, store);

        let (log, store) = start(root.path(), false, !masstree, false, deferred());
        assert_eq!(get(&store, b"a").as_deref(), Some(&b"4"[..]));
        assert_eq!(get(&store, b"z").as_deref(), Some(&b"2"[..]));
        assert!(!log.lookup(transaction.id).unwrap().unwrap().unresolved());
        log.flush().unwrap();
        for (table, key, value) in writes {
            assert_eq!(
                store
                    .log
                    .snapshot_get(*table, key, MakoTimestamp::new(11, 0, 1).unwrap())
                    .unwrap()
                    .as_deref(),
                *value
            );
        }
        stop(log, store);
    }
    // The same transaction has the same saved bytes and hash on both.
    assert_eq!(saved[0], saved[1]);
}

#[test]
fn a_preloaded_store_starts_its_log_without_removed_or_aborted_rows() {
    let root = tempfile::tempdir().unwrap();
    let preload = |store: &Store| {
        let mut worker = store.database.worker().unwrap();
        let table = store.table(target().access.table).unwrap().tree;
        let mut tx = worker.begin().unwrap();
        for key in 0..300_u32 {
            tx.put(&table, &key.to_be_bytes(), b"seed").unwrap();
        }
        tx.commit().unwrap();
        // A whole page without a live row, and rows on both sides of it.
        let mut tx = worker.begin().unwrap();
        for key in 100..290_u32 {
            assert!(tx.remove(&table, &key.to_be_bytes()).unwrap());
        }
        tx.commit().unwrap();
        let mut tx = worker.begin().unwrap();
        assert!(tx.insert(&table, b"aborted", b"never").unwrap());
        tx.abort().unwrap();
        // What the export will meet: absent rows without a time.
        let page = worker.checkpoint_page(&table, None, 1000).unwrap();
        let absent = |key: &[u8]| {
            page.rows
                .iter()
                .any(|r| r.key == key && r.value.is_none() && r.commit_time.is_zero())
        };
        assert!(absent(&100_u32.to_be_bytes()) && absent(b"aborted"));
    };
    let (log, store) = start_with(root.path(), true, true, false, deferred(), preload);
    let check = |store: &Arc<Store>| {
        for (key, live) in [(99_u32, true), (100, false), (289, false), (290, true)] {
            assert_eq!(get(store, &key.to_be_bytes()).is_some(), live, "{key}");
        }
        assert_eq!(get(store, b"aborted"), None);
    };
    check(&store);
    put(&store, &100_u32.to_be_bytes(), b"again");
    stop(log, store);
    for masstree in [false, true] {
        let (log, store) = start(root.path(), false, masstree, false, deferred());
        assert!(get(&store, &100_u32.to_be_bytes()).is_some());
        assert_eq!(get(&store, &101_u32.to_be_bytes()), None);
        assert_eq!(get(&store, b"aborted"), None);
        stop(log, store);
    }
}

#[test]
fn interrupted_founder_cannot_fork_the_log_before_a_deferred_write() {
    use std::{os::unix::process::ExitStatusExt, process::Command};
    const ROOT: &str = "MAKO_DEFERRED_FOUNDER_TEST";
    if let Some(path) = std::env::var_os(ROOT) {
        let root = Path::new(&path);
        let (log, store) = start(root, !root.join("log").exists(), true, false, deferred());
        put(&store, b"key", b"acknowledged");
        assert_eq!(log.materialized_position().unwrap().index, 1);
        assert!(log.status().unwrap().committed.index > 1);
        eprintln!("deferred write acknowledged");
        std::process::abort();
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let crash = |first| {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "interrupted_founder_cannot_fork_the_log_before_a_deferred_write",
                "--nocapture",
            ])
            .env(ROOT, root);
        if first {
            child.env("RAFT_HOST_CRASH_POINT", "bootstrap.first");
        }
        let output = child.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{stderr}");
        let message = if first {
            "crash point bootstrap.first"
        } else {
            "deferred write acknowledged"
        };
        assert!(stderr.contains(message), "{stderr}");
    };
    for first in [true, false] {
        crash(first);
        let other = root.join("b");
        let error = try_start(root, other.clone(), false, true, false, deferred(), |_| ())
            .err()
            .expect("changed journal location");
        assert_eq!(error.code, ErrorCode::Corruption, "{error}");
        assert!(error.message.contains("journal"), "{error}");
        assert!(!other.exists());
    }
    let (log, store) = start(root, false, true, false, deferred());
    assert_eq!(get(&store, b"key"), Some(b"acknowledged".to_vec()));
    stop(log, store);
}

#[cfg(feature = "test-hooks")]
#[test]
fn incomplete_initial_export_requires_the_matching_full_source() {
    const ROOT: &str = "MAKO_STOP_SEED_EXPORT";
    let preload = |store: &Store, end: u32| {
        let mut worker = store.database.worker().unwrap();
        let table = store.table(target().access.table).unwrap().tree;
        for n in 0..end {
            worker
                .replay(&table, &n.to_be_bytes(), Some(b"seed"), raw(5).commit_time)
                .unwrap();
        }
    };
    if let Some(root) = std::env::var_os(ROOT) {
        start_with(Path::new(&root), true, true, false, deferred(), |s| {
            preload(s, 300)
        });
        panic!("missed seed export crash");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "incomplete_initial_export_requires_the_matching_full_source",
        ])
        .env(ROOT, root)
        .env("STO_ROCKS_ADOPTION_CRASH", "seed-page")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(86), "{output:?}");
    let count = || {
        let data = mako_storage_rocksdb::backing(root.join("data"), 0, true).unwrap();
        let rows = data.page(1, None, 512).unwrap().rows.len();
        assert_eq!(data.pending_import().unwrap().is_some(), rows != 300);
        assert_eq!(data.bootstrap_pending().unwrap(), rows != 300);
        assert_eq!(data.history_mark(), (MakoTimestamp::ZERO, 0));
        rows
    };
    assert_eq!(count(), 128);
    for (masstree, end) in [(false, 0), (true, 0), (true, 128), (true, 290)] {
        let error = try_start(
            root,
            root.join("log"),
            false,
            masstree,
            false,
            deferred(),
            |s| {
                if end != 0 {
                    preload(s, end)
                }
            },
        )
        .err()
        .expect("incomplete import published");
        assert!(
            error.message.contains("import"),
            "{masstree}/{end}: {error}"
        );
        assert!(!root.join("log").exists());
        assert_eq!(count(), 128);
    }
    let (log, store) = start_with(root, false, true, false, deferred(), |s| preload(s, 300));
    assert_eq!(get(&store, &299_u32.to_be_bytes()), Some(b"seed".to_vec()));
    stop(log, store);
    assert_eq!(count(), 300);
    let (log, store) = start(root, false, false, false, deferred());
    assert_eq!(get(&store, &299_u32.to_be_bytes()), Some(b"seed".to_vec()));
    assert_ne!(
        store
            .database
            .persistent()
            .unwrap()
            .initial_state_id()
            .unwrap(),
        [0; 32]
    );
    stop(log, store);
}
