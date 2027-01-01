//! Exercise the last fallible steps of opening a live host and a shard.
use super::*;
use crate::{
    gateway,
    migration::{Kind, TableSpec},
    receiver::RunningShard,
    rpc::Network,
    storage::test_store::TestStore,
};
use mako_storage_api as api;
use std::{cell::Cell, net::TcpListener, thread};

pub(super) fn schema() -> Arc<Schema> {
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

thread_local! {
    static FAIL_POSITION: Cell<bool> = const { Cell::new(false) };
    static FAIL_TIMER: Cell<Option<&'static str>> = const { Cell::new(None) };
}

pub(super) fn timer_start(name: &str) -> Result<()> {
    if FAIL_TIMER.get() == Some(name) {
        FAIL_TIMER.take();
        return Err(storage(format!("injected {name} startup failure")));
    }
    Ok(())
}

pub(super) fn position(actual: api::Result<api::LogPosition>) -> api::Result<api::LogPosition> {
    if FAIL_POSITION.replace(false) {
        assert!(actual.is_ok());
        return Err(api::Error {
            kind: api::ErrorKind::Fatal,
            message: "injected post-start position I/O".into(),
        });
    }
    actual
}

#[cfg(any(feature = "test-hooks", feature = "adoption-test-hooks"))]
#[test]
fn pending_async_creation_resumes_with_create_disabled() {
    use crate::node::RunningNode;
    use std::{os::unix::process::ExitStatusExt, process::Command};
    const ROOT: &str = "MAKO_PENDING_ASYNC_TEST";
    let open = |root: &Path, create| {
        let window = if std::env::var_os(ROOT).is_some() {
            17
        } else {
            0
        };
        RunningNode::start(serde_json::from_value(serde_json::json!({
            "engine": {"kind":"rocksdb", "directory":root.join("data"), "history":{"window":window}},
            "persistence": {"directory":root, "create":create, "sync_writes":false},
            "owner":0, "nodes":1, "listen":mako_test_ports::address(),
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
        })).unwrap())
    };
    if let Some(root) = std::env::var_os(ROOT) {
        let root = Path::new(&root);
        open(root, !root.join("data.mako/ADOPTING").exists()).unwrap();
        panic!("missed bootstrap cut");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(open(root, false).is_err());
    assert!(!root.join("data.mako").exists());
    for point in [
        "marker",
        "data-id",
        "selector",
        "schema",
        "schema-ready",
        "bootstrap.first",
        "bootstrap.first-flushed",
        "bootstrap.applied",
        "before-remove",
        "removed",
    ] {
        let raft = point.starts_with("bootstrap.");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "log::startup::pending_async_creation_resumes_with_create_disabled",
                "--nocapture",
            ])
            .env(ROOT, root)
            .env(
                if raft {
                    "RAFT_HOST_CRASH_POINT"
                } else {
                    "STO_ROCKS_ADOPTION_CRASH"
                },
                point,
            )
            .output()
            .unwrap();
        if raft {
            assert_eq!(
                output.status.signal(),
                Some(libc::SIGABRT),
                "{point}: {output:?}"
            );
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&format!("crash point {point}"))
            );
        } else {
            assert_eq!(output.status.code(), Some(86), "{point}: {output:?}");
        }
        if point == "bootstrap.first" {
            // An alias of just the controller cannot relocate the journal
            // independently of the stopped data it still points at.
            let other = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(root.join("data.mako"), other.path().join("data.mako"))
                .unwrap();
            let before = (files(root), files(other.path()));
            let error = open(other.path(), false)
                .err()
                .expect("controller alias started another journal");
            assert_eq!(error.code, ErrorCode::Corruption, "{error}");
            assert!(error.message.contains("journal"), "{error}");
            assert_eq!(before, (files(root), files(other.path())));
        }
    }
    let node = open(root, false).unwrap();
    let status = node.store.log.history(None).unwrap();
    assert_eq!(status.window, wire::HistoryWindow::Seconds(0));
    assert!(status.cutoff.is_zero());
    drop(node);
    assert!(!root.join("data.mako/ADOPTING").exists());
    std::fs::rename(root.join("log"), root.join("saved")).unwrap();
    assert_eq!(open(root, true).err().unwrap().code, ErrorCode::Corruption);
    assert!(!root.join("log").exists());
}

#[test]
fn failed_replica_start_releases_leases_with_retained_store() {
    let dir = tempfile::tempdir().unwrap();
    let socket = mako_test_ports::listener();
    let address = socket.local_addr().unwrap().to_string();
    let config = raft_host::Config {
        group: 37,
        node: 1,
        peers: vec![raft_host::Peer {
            id: 1,
            address: address.clone(),
            endpoint: String::new(),
        }],
        listen: address.clone(),
        directory: dir.path().join("log"),
        create: true,
        ..Default::default()
    };
    let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_rocksdb::database(dir.path().join("engine"), 0, true).unwrap(),
    )
    .unwrap();
    // Supply an independent backing by value. Only the host can retain that
    // lease on failure. Keep both the caller's Store and Log across the retry.
    let start = |create| {
        let mut config = config.clone();
        config.create = create;
        let backing = mako_storage_rocksdb::backing(dir.path().join("data"), 0, true).unwrap();
        log.start_materialized(
            config,
            &store,
            schema(),
            b"rows".to_vec(),
            backing,
            Default::default(),
        )
    };
    drop(socket);
    FAIL_POSITION.set(true);
    let error = start(true).unwrap_err();
    assert_eq!(error.code, ErrorCode::Fatal);
    assert_eq!(error.message, "injected post-start position I/O");
    assert!(store.raft.get().is_none());
    assert!(log.host().is_err());
    drop(TcpListener::bind(&address).unwrap());
    // The failed startup already published the random ID. The retry must
    // reacquire both leases and recover that ID with the original label.
    let assigned = {
        let backing = mako_storage_rocksdb::backing(dir.path().join("data"), 0, true).unwrap();
        let mut existing = config.clone();
        existing.create = false;
        existing.initial_state = backing.initial_state_id().unwrap();
        raft_host::JournalInspection::replicated(
            &existing,
            &JournalPlacement::Local,
            &backing.database_id().unwrap(),
        )
        .unwrap()
        .group()
    };
    assert_ne!(assigned, 0);
    assert_ne!(assigned, config.group);
    start(false).unwrap();
    assert_eq!(log.host().unwrap().status().group, assigned);
    log.shutdown();
}

struct BrokenWorker;
impl api::Backend for BrokenWorker {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn kind(&self) -> api::EngineKind {
        api::EngineKind::Model
    }
    fn worker(&self) -> api::Result<Box<dyn api::WorkerBackend>> {
        Err(api::Error {
            kind: api::ErrorKind::Fatal,
            message: "gateway worker initialization failed".into(),
        })
    }
}

#[test]
fn gateway_worker_failure_returns_and_releases_membership_thread() {
    let store = Store::with_engine(
        0,
        false,
        Arc::new(MemoryLog::new(0)),
        api::Database::new(BrokenWorker),
    )
    .unwrap();
    let weak = Arc::downgrade(&store);
    let (send, recv) = mpsc::sync_channel(1);
    let opener = thread::spawn(move || {
        let gateway = gateway::Config {
            schema: schema(),
            workers: 1,
            replicas: BTreeMap::new(),
            endpoints: BTreeMap::new(),
        };
        let error = RunningShard::start_with_gateway(
            store,
            Arc::new(Network::default()),
            &mako_test_ports::address(),
            1,
            1,
            4,
            gateway,
        )
        .err()
        .expect("gateway worker unexpectedly started");
        send.send(error).unwrap();
    });
    let error = recv
        .recv_timeout(Duration::from_secs(10))
        .expect("gateway open hung");
    opener.join().unwrap();
    assert_eq!(error.code, ErrorCode::Fatal);
    assert_eq!(error.message, "gateway worker initialization failed");
    assert!(weak.upgrade().is_none());
}

#[test]
fn durable_decision_without_registration_is_corruption_only_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let start = |create| {
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let engine = mako_storage_rocksdb::database(dir.path().join("data"), 0, true).unwrap();
        let store = Store::with_engine(0, false, log.clone(), engine).unwrap();
        log.start_engine(
            raft_host::LocalConfig {
                group: 0,
                initial_state: [0; 32],
                directory: dir.path().join("log"),
                create,
                sync_writes: true,
            },
            &store,
            schema(),
            b"rows".to_vec(),
        )?;
        Ok::<_, Error>((TestStore(store), log))
    };
    let record = Record::Decide {
        transaction: crate::application::tests::transaction(),
        outcome: journal::Outcome::Commit,
    };
    // An invalid client request still has its ordinary validation error.
    let invalid = journal::preflight(0, true, None, &record).unwrap_err();
    assert_eq!(invalid.code, ErrorCode::Invalid);
    let command = JournalCommand {
        version: COMMAND_VERSION,
        incarnation: 1,
        sequence: 1,
        stamp: Stamp::at(1),
        operation: Operation::Record(Box::new(record)),
    };
    {
        let (_store, log) = start(true).unwrap();
        let binding = log.binding.get().unwrap();
        // Bypass preflight to put the impossible transition on the real log.
        let proposal = binding
            .host
            .propose(1, wire::encode(&command).unwrap(), false)
            .unwrap();
        assert!(matches!(
            proposal.status(),
            ProposalStatus::StorageFailed(_)
        ));
        assert_eq!(binding.host.status().committed.index, 2);
        assert_eq!(binding.host.status().applied.index, 1);
    }
    let error = start(false).err().expect("accepted invalid durable Decide");
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
    assert!(error.message.contains(&invalid.message), "{error}");
}

#[test]
fn checkpoint_origin_read_error_after_inspection_is_retryable() {
    use raft_host::{HostError, JournalInspection, LocalConfig, LocalHost};
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = LocalConfig {
        group: 0,
        initial_state: [0; 32],
        directory: dir.path().join("log"),
        create: true,
        sync_writes: true,
    };
    let (state, cut) = {
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let engine = mako_storage_rocksdb::database(dir.path().join("data"), 0, true).unwrap();
        let store = Store::with_engine(0, false, log.clone(), engine).unwrap();
        log.start_engine(cfg.clone(), &store, schema(), b"rows".to_vec())
            .unwrap();
        let cut = log.checkpoint().unwrap();
        let state = log.binding.get().unwrap().state.clone();
        log.shutdown();
        (state, cut)
    };
    cfg.create = false;
    let id = state.persistent.database_id().unwrap();
    let placement = JournalPlacement::Local;
    let inspect = || {
        let journal = JournalInspection::local(&cfg, &placement, &id).unwrap();
        let record = sto_rocksdb::recovery::Creation::load(&dir.path().join("data.mako"))
            .unwrap()
            .unwrap();
        let first = raft_host::Founding::decode(&record.settings).unwrap();
        let bootstrap =
            raft_host::Bootstrap::new(dir.path(), &first, &first, &id, false, record.journal);
        journal.plan_open(&bootstrap, &id, cut.index).unwrap()
    };
    let open = |journal: raft_host::PlannedJournal| {
        LocalHost::start_bound(
            cfg.clone(),
            state.clone(),
            &placement,
            Some(journal.into_binding()),
        )
    };
    // Force EISDIR at the application's second read, after the host has
    // authenticated the checkpoint and handed off the existing journal lease.
    let journal = inspect();
    let (position, image) = journal.checkpoint().unwrap();
    assert_eq!(position, cut);
    let marker = image.join("STO-CHECKPOINT");
    let saved = dir.path().join("saved");
    fs::rename(&marker, &saved).unwrap();
    fs::create_dir(&marker).unwrap();
    let error = open(journal).err().expect("accepted unreadable origin");
    assert!(matches!(error, HostError::Storage(_)), "{error:?}");
    fs::remove_dir(&marker).unwrap();
    fs::rename(&saved, &marker).unwrap();
    let journal = inspect();
    fs::rename(&marker, &saved).unwrap();
    fs::write(&marker, b"invalid").unwrap();
    let error = open(journal).err().expect("accepted damaged origin");
    assert!(matches!(error, HostError::Corruption(_)), "{error:?}");
    fs::rename(&saved, &marker).unwrap();
    assert_eq!(open(inspect()).unwrap().status().applied, cut);
}

thread_local! {
    static PAUSE_BEFORE_DRIVER: Cell<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>> =
        const { Cell::new(None) };
}

pub(super) fn before_driver() {
    if let Some((ready, resume)) = PAUSE_BEFORE_DRIVER.take() {
        ready.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}

#[test]
fn cloned_database_can_start_only_one_journal() {
    let dir = tempfile::tempdir().unwrap();
    let database = mako_storage_rocksdb::database(dir.path().join("data"), 0, true).unwrap();
    let start = |name| {
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let store = Store::with_engine(0, false, log.clone(), database.clone()).unwrap();
        log.start_engine(
            raft_host::LocalConfig {
                group: 0,
                initial_state: [0; 32],
                directory: dir.path().join(name),
                create: true,
                sync_writes: true,
            },
            &store,
            schema(),
            b"rows".to_vec(),
        )?;
        Ok::<_, Error>((store, log))
    };
    thread::scope(|scope| {
        let (ready, rx) = mpsc::sync_channel(1);
        let (resume, wait) = mpsc::sync_channel(1);
        let opener = scope.spawn(|| {
            PAUSE_BEFORE_DRIVER.set(Some((ready, wait)));
            start("a")
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let other = start("b");
        resume.send(()).unwrap();
        let (_store, log) = opener.join().unwrap().unwrap();
        assert!(log.status().unwrap().is_leader);
        let error = other.err().expect("second leader on the same database");
        assert_eq!(error.code, ErrorCode::Busy, "{error}");
        assert!(!dir.path().join("b").exists());
        log.shutdown();
    });
}

#[cfg(any(feature = "test-hooks", feature = "adoption-test-hooks"))]
#[test]
fn volatile_storage_and_async_logging_are_distinct_at_creation() {
    use crate::node::{Config, RunningNode};
    const ROOT: &str = "MAKO_VOLATILE_BOOTSTRAP_TEST";
    let open = |root: &Path, volatile: bool| {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":root.join("data")},
            "owner":0, "nodes":1, "listen":mako_test_ports::address(),
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
            "volatile":volatile
        }))
        .unwrap();
        if !volatile {
            cfg.persistence = Some(crate::node::PersistenceConfig {
                directory: root.to_owned(),
                create: !root.join("log").exists(),
                sync_writes: false,
            });
        }
        RunningNode::start(cfg)
    };
    if let Some(root) = std::env::var_os(ROOT) {
        open(
            Path::new(&root),
            std::env::var_os("MAKO_TEST_VOLATILE").is_some(),
        )
        .unwrap();
        panic!("missed bootstrap cut");
    }
    for volatile in [true, false] {
        for point in ["marker", "selector"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            if volatile {
                cmd.env("MAKO_TEST_VOLATILE", "yes");
            }
            let output = cmd
                .args([
                    "--exact",
                    "log::startup::volatile_storage_and_async_logging_are_distinct_at_creation",
                ])
                .env(ROOT, root)
                .env("STO_ROCKS_ADOPTION_CRASH", point)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(86), "{point}: {output:?}");
            for _ in 0..2 {
                let e = open(root, !volatile)
                    .err()
                    .expect("changed persistence mode");
                assert_eq!(e.code, ErrorCode::Corruption, "{e}");
                assert!(e.message.contains("mode"), "{e}");
                drop(open(root, volatile).unwrap());
            }
        }
    }
}

thread_local! {
    static PAUSE_BEFORE_DATA_LOCK: Cell<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>> =
        const { Cell::new(None) };
}

pub(super) fn before_data_lock() {
    if let Some((ready, resume)) = PAUSE_BEFORE_DATA_LOCK.take() {
        ready.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}

type FileInventory = BTreeMap<std::path::PathBuf, (u64, i64, i64, Vec<u8>)>;
fn files(root: &Path) -> FileInventory {
    use std::{fs, os::unix::fs::MetadataExt};
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let m = fs::symlink_metadata(&path).unwrap();
        let bytes = if m.is_dir() {
            result.extend(files(&path));
            Vec::new()
        } else if m.is_symlink() {
            fs::read_link(&path)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else {
            fs::read(&path).unwrap()
        };
        result.insert(path, (m.ino(), m.ctime(), m.ctime_nsec(), bytes));
    }
    result
}

#[test]
fn losing_creator_cannot_reopen_a_finished_but_empty_learner() {
    use crate::node::{Config, RunningNode};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let local = learner(root);
    let mut cfg: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data")},
        "owner":0, "nodes":1, "listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
        "replication":{"directory":root,"create":true,"group":91,"id":2,
            "listen":local.listen,"address":local.address,
            "peers":[{"id":1,"address":local.peers[0].address}]}
    }))
    .unwrap();
    let (ready, rx) = mpsc::sync_channel(1);
    let (resume, wait) = mpsc::sync_channel(1);
    let loser = cfg.clone();
    let opener = thread::spawn(move || {
        PAUSE_BEFORE_DATA_LOCK.set(Some((ready, wait)));
        RunningNode::start(loser).err()
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
    drop(RunningNode::start(cfg.clone()).unwrap());
    assert!(root.join("data.mako/CREATED").is_file());
    let before = files(root);
    resume.send(()).unwrap();
    let error = opener
        .join()
        .unwrap()
        .expect("the second creator opened the finished learner");
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
    assert_eq!(files(root), before);
    cfg.replication.as_mut().unwrap().create = false;
    drop(RunningNode::start(cfg).unwrap());
}

#[test]
fn losing_creator_inspects_the_winners_generation_under_lock() {
    use crate::{
        gateway_client::GatewayClient,
        node::{Config, RunningNode},
        wire::RouteRequest,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cfg: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data")},
        "owner":0, "nodes":1, "listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
        "persistence":{"directory":root.join("a"),"create":true}
    }))
    .unwrap();
    let mut loser = cfg.clone();
    loser.warehouses_per_shard = 2;
    loser.tables[0].warehouse = true;
    loser.persistence.as_mut().unwrap().directory = root.join("b");
    let (ready, rx) = mpsc::sync_channel(1);
    let (resume, wait) = mpsc::sync_channel(1);
    let opener = thread::spawn(move || {
        PAUSE_BEFORE_DATA_LOCK.set(Some((ready, wait)));
        RunningNode::start(loser).err().expect("second journal")
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let access = |node: &RunningNode, write| {
        let mut client =
            GatewayClient::connect(node.address().into(), Duration::from_secs(10)).unwrap();
        let target = client
            .resolve(RouteRequest {
                table: Some(1),
                name: None,
                warehouse: 0,
                key: b"key".to_vec(),
            })
            .unwrap();
        if write {
            client.put(target.clone(), b"key", b"winner").unwrap();
        }
        assert_eq!(client.get(target, b"key").unwrap().unwrap(), b"winner");
        assert_eq!(
            node.store
                .database
                .persistent()
                .unwrap()
                .table_ids()
                .unwrap(),
            [1]
        );
    };
    {
        let node = RunningNode::start(cfg.clone()).unwrap();
        access(&node, true);
    }
    let before = files(root);
    resume.send(()).unwrap();
    let error = opener.join().unwrap();
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
    let after = files(root);
    for path in before.keys().chain(after.keys()) {
        assert!(
            before.get(path) == after.get(path),
            "lost race changed {}",
            path.display()
        );
    }
    cfg.persistence.as_mut().unwrap().create = false;
    access(&RunningNode::start(cfg).unwrap(), false);
}

// Hold an upgraded Store in the actual replay worker while the opener fails
// its second bind. Use per-opener hooks so unrelated tests cannot consume them.
type ListenerHook = Box<dyn FnOnce(&Store)>;
type ReplayPause = (
    bool,
    Arc<AtomicBool>,
    mpsc::SyncSender<()>,
    mpsc::Receiver<()>,
);
thread_local! {
    static BEFORE_LISTENER: Cell<Option<ListenerHook>> = const { Cell::new(None) };
    pub(super) static REPLAY_PAUSE: Cell<Option<ReplayPause>> = const { Cell::new(None) };
}

pub(crate) fn before_listener(store: &Store) {
    if let Some(hook) = BEFORE_LISTENER.take() {
        hook(store);
    }
}

pub(super) fn with_store(pause: &mut Option<ReplayPause>, rows: bool) {
    if pause
        .as_ref()
        .is_some_and(|p| p.0 == rows && p.1.load(Ordering::Acquire))
    {
        let (_, _, held, release) = pause.take().unwrap();
        held.send(()).unwrap();
        release.recv_timeout(Duration::from_secs(30)).unwrap();
    }
}

fn fail_second_listener(accelerated: bool) {
    use crate::{
        application::tests::{commit_records, transaction},
        node::{Config, RunningNode},
    };
    const WAIT: Duration = Duration::from_secs(20);
    let dir = tempfile::tempdir().unwrap();
    let raft = mako_test_ports::listener();
    let address = raft.local_addr().unwrap().to_string();
    let occupied = mako_test_ports::listener();
    let endpoint = occupied.local_addr().unwrap().to_string();
    let mut retry: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":dir.path().join("data"), "masstree":accelerated},
        "owner":0, "nodes":1, "workers":1, "gateway_workers":1, "listen":endpoint,
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
        "replication":{"group":70, "id":1, "listen":address, "directory":dir.path(),
          "peers":[{"id":1,"address":address,"endpoint":endpoint}], "create":true}
    }))
    .unwrap();
    drop(raft);
    let cfg = retry.clone();
    let (held, upgraded) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let (binding, bind) = mpsc::sync_channel(1);
    let (done, result) = mpsc::sync_channel(1);
    let opener = thread::spawn(move || {
        let armed = Arc::new(AtomicBool::new(false));
        REPLAY_PAUSE.set(Some((accelerated, armed.clone(), held, resume)));
        BEFORE_LISTENER.set(Some(Box::new(move |store| {
            // Submit through Raft directly so apply sees the same command as
            // a follower without a matching local transaction.
            let host = store.raft.get().unwrap();
            let until = Instant::now() + WAIT;
            let term = loop {
                let s = host.status();
                assert!(s.failure.is_none() && Instant::now() < until, "{s:?}");
                if s.is_leader && s.applied.term == s.term {
                    break s.term;
                }
                thread::sleep(Duration::from_millis(5));
            };
            let tx = transaction();
            let row = redo::Row {
                table: 1,
                key: b"held".to_vec(),
                value: Some(b"saved".to_vec()),
                commit_time: tx.commit_time,
            };
            armed.store(true, Ordering::Release);
            let stop = if accelerated { 3 } else { 1 };
            for (i, record) in commit_records(&tx, row).into_iter().enumerate() {
                let command = JournalCommand {
                    version: COMMAND_VERSION,
                    incarnation: 1,
                    sequence: i as u64 + 1,
                    stamp: Stamp::at(i as u64 + 1),
                    operation: Operation::Record(Box::new(record)),
                };
                let proposal = host.propose(term, wire::encode(&command).unwrap()).unwrap();
                if i == stop {
                    upgraded.recv_timeout(WAIT).expect("no work in replay");
                    binding.send(()).unwrap();
                    return;
                }
                assert_eq!(proposal.wait(WAIT), ProposalStatus::Applied);
            }
        })));
        done.send(
            RunningNode::start(cfg)
                .err()
                .expect("occupied transaction port"),
        )
        .unwrap();
    });
    bind.recv_timeout(WAIT + WAIT)
        .expect("Raft did not reach replay");
    let early = result.recv_timeout(Duration::from_secs(1));
    assert!(
        matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
        "opener returned with live replay and store leases: {early:?}"
    );
    release.send(()).unwrap();
    let error = result.recv_timeout(WAIT).expect("startup teardown hung");
    assert_eq!(error.code, ErrorCode::Transport, "{error}");
    opener.join().unwrap();
    drop(occupied);
    drop(TcpListener::bind(&address).unwrap());
    retry.replication.as_mut().unwrap().create = false;
    let node = RunningNode::start(retry).unwrap();
    assert_eq!(node.address(), endpoint);
    assert!(node.store.raft.get().unwrap().status().applied.index >= 3);
}

#[test]
fn failed_listener_waits_for_replica_table_worker() {
    fail_second_listener(false);
}

#[test]
fn failed_listener_cannot_start_cleanup_before_serving() {
    use crate::node::{Config, RunningNode};
    use sto_core::clock::MakoTimestamp;
    let dir = tempfile::tempdir().unwrap();
    let config = |create, listen: &str, window: wire::HistoryWindow| -> Config {
        serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":dir.path().join("data"),"history":{"window":window}},
            "persistence":{"directory":dir.path(),"create":create,"sync_writes":true},
            "owner":0,"nodes":1,"listen":listen,
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
        }))
        .unwrap()
    };
    let (position, clock) = {
        let node =
            RunningNode::start(config(true, &mako_test_ports::address(), wire::HistoryWindow::KeepAll)).unwrap();
        let mut worker = node.store.database.worker().unwrap();
        crate::client::Client::new(
            node.network.clone(),
            Default::default(),
            wire::Stream { node: 0, worker: 1 },
            0,
            Duration::from_secs(5),
        )
        .unwrap()
        .run(node.store.clone(), &mut worker, |tx| {
            tx.mutate_routed(
                &node.schema,
                wire::TableKey {
                    table: 1,
                    warehouse: 0,
                },
                wire::Mutation::Put,
                b"key",
                b"value",
            )
        })
        .unwrap();
        let data = node.store.database.persistent().unwrap();
        (data.position().unwrap(), data.history_clock().unwrap())
    };
    assert!(!clock.is_zero());
    let occupied = mako_test_ports::listener();
    let address = occupied.local_addr().unwrap().to_string();
    let retry = config(false, &address, wire::HistoryWindow::Seconds(0));
    BEFORE_LISTENER.set(Some(Box::new(move |store| {
        let data = store.database.persistent().unwrap();
        assert!(!data.bootstrap_pending().unwrap());
        assert_eq!(
            store.log.history(None).unwrap().window,
            wire::HistoryWindow::Seconds(0)
        );
        // A real poll would propose a cutoff for the row waiting above.
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(data.history_mark(), (MakoTimestamp::ZERO, 0));
        assert_eq!(data.position().unwrap(), position);
    })));
    FAIL_TIMER.set(Some("mako-expiry"));
    let error = RunningNode::start(retry.clone())
        .err()
        .expect("occupied port");
    assert_eq!(error.code, ErrorCode::Transport, "{error}");
    assert_eq!(FAIL_TIMER.take(), Some("mako-expiry"));
    assert!(BEFORE_LISTENER.take().is_none());
    drop(occupied);

    // The failed opener must release both leases and leave the row for
    // the successful opener's first collector tick.
    BEFORE_LISTENER.set(Some(Box::new(move |store| {
        let data = store.database.persistent().unwrap();
        assert_eq!(data.position().unwrap(), position);
        assert_eq!(data.history_mark(), (MakoTimestamp::ZERO, 0));
    })));
    let node = RunningNode::start(retry).unwrap();
    let data = node.store.database.persistent().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while data.history_mark().0 < clock {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(data.position().unwrap().index > position.index);
}

fn open_shard(root: &Path) -> crate::node::RunningNode {
    crate::node::RunningNode::start(serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data"),"history":{"window":"keep_all"}},
        "persistence":{"directory":root,"create":true,"sync_writes":true},
        "owner":0,"nodes":2,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
    })).unwrap()).unwrap()
}

#[test]
fn a_history_drain_does_not_announce_a_change_of_journal_owner() {
    let dir = tempfile::tempdir().unwrap();
    let node = open_shard(dir.path());
    let handle = crate::node::Handle::from(&node);
    let wait = Duration::from_secs(5);
    let term = handle.check_authority(wait).unwrap();
    thread::scope(|scope| {
        let pause = node.store.coordinators.write();
        let deadline = Instant::now() + wait;
        let check = scope.spawn(|| handle.check_authority(wait));
        while !node.store.journal_owner.is_locked() {
            assert!(Instant::now() < deadline && !check.is_finished());
            thread::yield_now();
        }
        // The local coordinator already owns a permit. Its own participant must
        // be able to enter even after the collector paused new coordinators.
        drop(node.store.protect_participant(0).unwrap());
        assert!(!check.is_finished());
        drop(pause);
        assert_eq!(check.join().unwrap().unwrap(), term);
    });
}

#[cfg(feature = "masstree-engine")]
#[test]
fn the_idle_collector_sees_rows_waiting_for_materialization() {
    let dir = tempfile::tempdir().unwrap();
    let log = Log::<Mode>::new(Duration::from_secs(5)).unwrap();
    let store = TestStore(Store::new(0, false, log.clone()).unwrap());
    store.history.configure(
        crate::history::Scope::Single,
        wire::HistoryOptions {
            window: Some(wire::HistoryWindow::Seconds(0)),
            ..Default::default()
        },
    );
    let backing = mako_storage_rocksdb::backing(dir.path().join("data"), 0, true).unwrap();
    let schema = schema();
    let key = wire::TableKey {
        table: 1,
        warehouse: 0,
    };
    let mut worker = store.database.worker().unwrap();
    store.open(&mut worker, key, 1).unwrap();
    log.start_materialized(
        Mode::Local(raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 77,
            directory: dir.path().join("log"),
            create: true,
            sync_writes: true,
        }),
        &store,
        schema.clone(),
        b"rows".to_vec(),
        backing.clone(),
        MaterializationOptions {
            interval: Duration::from_secs(3600),
            ..Default::default()
        },
    )
    .unwrap();
    let mut client = crate::client::Client::new(
        Arc::new(Network::default()),
        Default::default(),
        wire::Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    for value in [b"first".as_slice(), b"last"] {
        client
            .run(store.clone(), &mut worker, |tx| {
                tx.mutate_routed(&schema, key, wire::Mutation::Put, b"key", value)
            })
            .unwrap();
    }
    assert!(backing.history_clock().unwrap().is_zero());
    let (status, clock) = log.history_status().unwrap();
    assert!(!clock.is_zero());
    assert_eq!(status.held_by, wire::HistoryLimit::Window);
    let _collector = history::Collector::start(&store, &log, Duration::from_secs(3600)).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while backing.history_mark().0 < clock {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    // The native high clock includes the cutoff, but the row itself must
    // still carry the decision time observed in the deferred batch.
    let cutoff = backing.history_mark().0;
    assert_eq!(backing.history_clock().unwrap(), cutoff);
    assert_eq!(
        store.log.history(None).unwrap().held_by,
        wire::HistoryLimit::CaughtUp
    );
    let row = backing.snapshot_get(1, b"key", cutoff).unwrap();
    assert_eq!(row.commit_time.timestamp(), clock);
    assert_eq!(row.value.unwrap(), b"last");
}

#[test]
fn a_submitted_prepare_blocks_sharded_read_closure_before_apply() {
    let dir = tempfile::tempdir().unwrap();
    let node = open_shard(dir.path());
    let store = &node.store;
    let binding = store.local.get().unwrap().binding.get().unwrap();
    let term = binding.host.leader_term().unwrap();
    let t = |n| MakoTimestamp::new(n, 0, 1).unwrap();
    // Model the interval between publishing a proposal in the gate and
    // receiving its first host reply. No journal entry can cover it yet.
    let pending = |vote| PendingCommand {
        term,
        bytes: vec![],
        vote,
    };
    {
        let mut gate = binding.state.gate.lock();
        gate.pending.insert((1, 1), pending(None));
        gate.pending.insert((1, 2), pending(Some(t(30))));
        gate.pending.insert((1, 3), pending(Some(t(20))));
    }
    assert_eq!(store.log.history(None).unwrap().oldest_unfinished, None);
    drop(store.read_snapshot_at(t(19)).unwrap());
    for at in [20, 21, 30] {
        assert!(
            matches!(store.read_snapshot_at(t(at)), Err(e) if e.code == ErrorCode::SnapshotTooOld)
        );
    }
    {
        let mut gate = binding.state.gate.lock();
        assert_eq!(gate.closed, t(19));
        gate.pending.remove(&(1, 3)).unwrap();
    }
    drop(store.read_snapshot_at(t(20)).unwrap());
    let mut gate = binding.state.gate.lock();
    assert_eq!(gate.closed, t(20));
    gate.pending.clear();
}

#[test]
fn failed_timer_start_releases_the_listener_and_both_leases() {
    use crate::node::{Config, RunningNode};

    let dir = tempfile::tempdir().unwrap();
    let address = mako_test_ports::socket_addr();
    let config = |create| -> Config {
        serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":dir.path().join("data")},
            "persistence":{"directory":dir.path(),"create":create,"sync_writes":true},
            "owner":0,"nodes":1,"listen":address.to_string(),
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
        })).unwrap()
    };
    // The second failure also has a live expiry worker to join.
    for (create, name) in [(true, "mako-expiry"), (false, "mako-history")] {
        FAIL_TIMER.set(Some(name));
        let error = RunningNode::start(config(create)).err().expect("injected failure");
        assert!(FAIL_TIMER.take().is_none());
        assert_eq!(error.message, format!("injected {name} startup failure"));
        drop(TcpListener::bind(address).unwrap());
    }
    let mut node = RunningNode::start(config(false)).unwrap();
    let data = node.store.database.persistent().unwrap();
    assert!(!data.bootstrap_pending().unwrap());
    assert_eq!(data.position().unwrap().index, 1);
    node.store.log.checkpoint().unwrap();
    node.shutdown();
    drop(TcpListener::bind(address).unwrap());
    // The retained node still owns its data, but shutdown must have
    // joined replay and closed the journal, including checkpoint rotation.
    let binding = node.store.local.get().unwrap().binding.get().unwrap();
    assert!(binding.state.replay.thread.lock().is_none());
    let lease = std::fs::File::open(dir.path().join(".log.lock")).unwrap();
    lease.try_lock().unwrap();
}

#[test]
fn group_expiry_failure_leaves_a_complete_publication_and_releases_all_members() {
    use crate::node::group::{Member, RunningGroup, StoragePlacement};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("group");
    let start = |create: bool| {
        let members = [11, 22].map(|id| Member {
            id,
            config: serde_json::from_value(serde_json::json!({
                "engine":{"kind":"rocksdb","directory":root.join(format!("databases/{id}"))},
                "owner":0, "nodes":1, "listen":mako_test_ports::address(),
                "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
                "persistence":{"directory":root,"create":create}
            }))
            .unwrap(),
            placement: StoragePlacement::Local,
        });
        RunningGroup::start(members.into(), StoragePlacement::Local)
    };

    FAIL_TIMER.set(Some("mako-expiry"));
    let error = start(true).err().expect("injected group expiry failure");
    assert_eq!(error.message, "injected mako-expiry startup failure");
    assert!(FAIL_TIMER.take().is_none());
    assert!(root.join("GROUP").is_file());
    assert!(!root.join("GROUP.creating").exists());
    FAIL_TIMER.set(Some("mako-history"));
    let error = start(false).err().expect("injected group history failure");
    assert_eq!(error.message, "injected mako-history startup failure");
    assert!(FAIL_TIMER.take().is_none());
    for id in [11, 22] {
        let member = root.join(format!("databases/{id}.mako"));
        assert!(member.join("CREATED").is_file());
        assert!(!member.join("ADOPTING").exists());
    }
    for _ in 0..2 {
        let group = start(false).unwrap();
        assert!(group.ready());
        assert_eq!(group.checkpoint().unwrap(), (1, 1));
    }
}

#[cfg(feature = "masstree-engine")]
#[test]
fn failed_listener_waits_for_masstree_replay() {
    fail_second_listener(true);
}

fn learner(root: &Path) -> raft_host::Config {
    let [local, voter] = [(); 2].map(|_| mako_test_ports::listener());
    let listen = local.local_addr().unwrap().to_string();
    raft_host::Config {
        group: 91,
        node: 2,
        listen: listen.clone(),
        address: listen,
        peers: vec![raft_host::Peer {
            id: 1,
            address: voter.local_addr().unwrap().to_string(),
            endpoint: String::new(),
        }],
        directory: root.join("log"),
        create: true,
        ..Default::default()
    }
}

#[test]
fn new_learner_checks_the_actual_rows_in_every_table() {
    for (deleted, page) in [(true, false), (false, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = mako_storage_rocksdb::database(root.join("data"), 0, true).unwrap();
        let application = db.persistent().unwrap();
        let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
        let store = Store::with_engine(0, false, log.clone(), db).unwrap();
        let schema = Schema::new(
            [1, 2]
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
        .unwrap();
        let time = crate::application::tests::transaction().commit_time;
        {
            let mut worker = store.database.worker().unwrap();
            for table in [1, 2] {
                store
                    .open(
                        &mut worker,
                        wire::TableKey {
                            table,
                            warehouse: 0,
                        },
                        table as u16,
                    )
                    .unwrap();
            }
            let last = store
                .table(wire::TableKey {
                    table: 2,
                    warehouse: 0,
                })
                .unwrap()
                .tree;
            if page {
                application
                    .bootstrap(&[redo::Row {
                        table: 2,
                        key: b"row".to_vec(),
                        value: Some(b"seed".to_vec()),
                        commit_time: time,
                    }])
                    .unwrap();
            } else {
                worker
                    .replay(
                        &last,
                        b"row",
                        (!deleted).then_some(b"seed".as_slice()),
                        time,
                    )
                    .unwrap();
            }
            if deleted {
                assert!(last.is_empty());
            }
        }
        assert_eq!(application.initial_state_id().unwrap(), [0; 32]);
        let before = application.page(2, None, 1).unwrap().rows;
        assert_eq!(before.len(), 1);
        let error = log
            .start_engine(learner(root), &store, schema, b"rows".to_vec())
            .expect_err("new learner accepted a position-zero row");
        assert!(error.message.contains("empty"), "{error}");
        assert!(!root.join("log").exists());
        assert_eq!(application.page(2, None, 1).unwrap().rows, before);
        assert!(application.bootstrap_pending().unwrap());
    }
}

#[test]
fn empty_backing_cannot_hide_preloaded_learner_rows() {
    for (deleted, compact) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
        let engine = mako_storage_rocksdb::database(root.join("engine"), 0, true).unwrap();
        let working = engine.persistent().unwrap();
        let store = Store::with_engine(0, false, log.clone(), engine).unwrap();
        {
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
            if compact {
                let before =
                    CommitTime::new(MakoTimestamp::new(10, 0, 1).unwrap(), Default::default());
                worker
                    .replay(&table.tree, b"row", Some(b"value"), before)
                    .unwrap();
            }
            worker
                .replay(
                    &table.tree,
                    b"row",
                    (!deleted).then_some(b"value".as_slice()),
                    crate::application::tests::transaction().commit_time,
                )
                .unwrap();
            assert_eq!(table.tree.is_empty(), deleted);
        }
        let mut rows = working.page(1, None, 1).unwrap().rows;
        assert_eq!(rows.len(), 1);
        if compact {
            // The separate working engine has lost even its last tombstone.
            // The data generation must still disqualify it as a fresh learner.
            let cutoff = rows[0].commit_time.timestamp();
            working
                .apply_history(
                    api::LogPosition { index: 1, term: 1 },
                    [1; 32],
                    cutoff,
                    &vec![],
                )
                .unwrap();
            mako_storage_rocksdb::native_database(&store.database)
                .unwrap()
                .compact_history()
                .unwrap();
            rows = working.page(1, None, 1).unwrap().rows;
            assert!(rows.is_empty());
            assert!(working.has_rows().unwrap());
        }
        let backing = mako_storage_rocksdb::backing(root.join("data"), 0, true).unwrap();
        let marker = root.join("data.mako/ADOPTING");
        let before = std::fs::read(&marker).unwrap();
        let error = log
            .start_materialized(
                learner(root),
                &store,
                schema(),
                b"rows".to_vec(),
                backing.clone(),
                Default::default(),
            )
            .expect_err("empty backing hid a preloaded working image");
        assert_eq!(error.code, ErrorCode::Invalid, "{error}");
        assert!(error.message.contains("empty"), "{error}");
        assert_eq!(std::fs::read(marker).unwrap(), before);
        assert!(!root.join("log").exists() && !root.join(".log.lock").exists());
        assert_eq!(working.page(1, None, 1).unwrap().rows, rows);
        assert!(!backing.has_rows().unwrap());
    }
}

#[cfg(feature = "masstree-engine")]
#[test]
fn new_learner_cannot_import_a_nonempty_working_image() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_masstree::database().unwrap(),
    )
    .unwrap();
    let application = mako_storage_rocksdb::backing(root.join("data"), 0, true).unwrap();
    {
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
        tx.put(&table.tree, b"row", b"value").unwrap();
        tx.commit().unwrap();
    }
    let marker = root.join("data.mako/ADOPTING");
    let before = std::fs::read(&marker).unwrap();
    let tables = application.table_ids().unwrap();
    let error = log
        .start_materialized(
            learner(root),
            &store,
            schema(),
            b"rows".to_vec(),
            application.clone(),
            Default::default(),
        )
        .expect_err("learner imported a seed");
    assert!(error.message.contains("empty"), "{error}");
    assert!(!root.join("log").exists() && !root.join(".log.lock").exists());
    assert_eq!(std::fs::read(marker).unwrap(), before);
    assert_eq!(application.table_ids().unwrap(), tables);
    if application.table_ids().unwrap().contains(&1) {
        assert!(application.page(1, None, 1).unwrap().rows.is_empty());
    }
}

#[cfg(feature = "masstree-engine")]
#[test]
fn empty_learner_can_keep_the_callers_loader_attached() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_masstree::database().unwrap(),
    )
    .unwrap();
    let store = TestStore(store);
    // A loader can still be attached after preparing the tables. It owns
    // the only worker slot on this thread, just as for a founding server.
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
    log.start_engine(learner(root), &store, schema(), b"rows".to_vec())
        .unwrap();
    assert!(log.host().unwrap().status().awaiting_snapshot);
    assert!(worker
        .checkpoint_page(&table.tree, None, 1)
        .unwrap()
        .rows
        .is_empty());
}

#[cfg(feature = "masstree-engine")]
#[test]
fn learner_checks_timed_deletes_before_creating_implicit_backing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
    let store = Store::with_engine(
        0,
        false,
        log.clone(),
        mako_storage_masstree::database().unwrap(),
    )
    .unwrap();
    let time = crate::application::tests::transaction().commit_time;
    let tree = {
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
        worker.replay(&table.tree, b"deleted", None, time).unwrap();
        assert!(table.tree.is_empty());
        assert_eq!(
            worker
                .checkpoint_page(&table.tree, None, 1)
                .unwrap()
                .rows
                .len(),
            1
        );
        table.tree
    };
    let error = log
        .start_engine(learner(root), &store, schema(), b"rows".to_vec())
        .expect_err("learner accepted a working tombstone");
    assert_eq!(error.code, ErrorCode::Invalid, "{error}");
    assert!(error.message.contains("empty"), "{error}");
    assert!(files(root).is_empty(), "learner created a backing or log");

    // A sweep can discard the old chain. The Masstree row header still
    // carries the time of the delete, even though the live count is zero.
    tree.collect_history(time.timestamp()).unwrap();
    let error = log
        .start_engine(learner(root), &store, schema(), b"rows".to_vec())
        .expect_err("learner accepted a swept Masstree tombstone");
    assert_eq!(error.code, ErrorCode::Invalid, "{error}");
    assert!(error.message.contains("empty"), "{error}");
    assert!(files(root).is_empty(), "learner created a backing or log");
}

#[test]
fn populated_volatile_store_stays_out_of_async_learner_bootstrap() {
    use crate::node::{Config, RunningNode};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cfg: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data")},
        "owner":0,"nodes":1,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
        "initial":[{"table":1,"key":[1],"value":[2]}],"volatile":true
    }))
    .unwrap();
    drop(RunningNode::start(cfg.clone()).unwrap());
    cfg.initial.clear();
    let mut changed = cfg.clone();
    changed.volatile = false;
    let log = learner(root);
    changed.replication = Some(crate::node::ReplicaConfig {
        promotion: Default::default(),
        group: log.group,
        id: log.node,
        listen: log.listen,
        address: Some(log.address),
        peers: vec![crate::node::ReplicaPeer {
            id: 1,
            address: log.peers[0].address.clone(),
            endpoint: "127.0.0.1:1".into(),
        }],
        directory: root.to_owned(),
        create: false,
        sync_writes: false,
    });
    let error = RunningNode::start(changed)
        .err()
        .expect("learner accepted volatile rows");
    assert!(error.message.contains("mode"), "{error}");
    assert!(!root.join("log").exists());
    let node = RunningNode::start(cfg).unwrap();
    let db = node.store.database.persistent().unwrap();
    assert_eq!(db.page(1, None, 1).unwrap().rows[0].value, Some(vec![2]));
}

#[test]
fn plain_reopen_cannot_enroll_a_just_created_unbound_engine() {
    for separate in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        let journal = dir.path().join("log");
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let engine = if separate {
            dir.path().join("engine")
        } else {
            path.clone()
        };
        let store = Store::with_engine(
            0,
            false,
            log.clone(),
            mako_storage_rocksdb::database(engine, 0, true).unwrap(),
        )
        .unwrap();
        let backing = separate.then(|| mako_storage_rocksdb::backing(&path, 0, true).unwrap());
        let marker = sto_rocksdb::control_path(&path).join("ADOPTING");
        let initial = std::fs::read(&marker).unwrap();
        let start = |create| {
            let config = raft_host::LocalConfig {
                group: 77,
                initial_state: [0; 32],
                directory: journal.clone(),
                create,
                sync_writes: true,
            };
            match &backing {
                Some(data) => log.start_materialized(
                    config,
                    &store,
                    schema(),
                    b"rows".to_vec(),
                    data.clone(),
                    Default::default(),
                ),
                None => log.start_engine(config, &store, schema(), b"rows".to_vec()),
            }
        };
        let error = start(false).expect_err("unbound engine invented permission to create");
        assert!(error.message.contains("explicit"), "{error}");
        assert!(!journal.exists() && !dir.path().join(".log.lock").exists());
        assert_eq!(std::fs::read(&marker).unwrap(), initial);
        let allocation = dir.path().join(".log.allocating");
        std::fs::write(&allocation, [42; 40]).unwrap();
        let error = start(true).expect_err("foreign founder allocation");
        assert_eq!(error.code, ErrorCode::Corruption, "{error}");
        assert_eq!(std::fs::read(&marker).unwrap(), initial);
        assert!(!journal.exists() && !dir.path().join(".log.lock").exists());
        std::fs::remove_file(allocation).unwrap();
        start(true).unwrap();
        assert!(!marker.exists() && journal.join("base/CURRENT").is_file());
        log.shutdown();
    }
}

#[test]
fn unknown_and_oversized_stored_table_ids_are_damage() {
    let mut errors = Vec::new();
    for extra in [2, 65536] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        let open = |create| {
            crate::node::RunningNode::start(serde_json::from_value(serde_json::json!({
            "engine": {"kind":"rocksdb", "directory":path},
            "persistence": {"directory":dir.path(), "create":create, "sync_writes":true},
            "owner":0, "nodes":1, "listen":mako_test_ports::address(),
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
        })).unwrap())
        };
        drop(open(true).unwrap());
        let db = sto_rocksdb::Database::open_distributed(&path, 0, true).unwrap();
        db.distributed_table(extra).unwrap();
        drop(db);
        let error = open(false).err().expect("unexpected catalog admitted");
        errors.push((extra, error.code, error.message));
    }
    assert!(
        errors
            .iter()
            .all(|(id, code, message)| *code == ErrorCode::Corruption
                && message.contains(&id.to_string())),
        "{errors:?}"
    );
}

#[cfg(any(feature = "test-hooks", feature = "adoption-test-hooks"))]
#[test]
fn losing_creator_cannot_claim_a_member_of_a_new_group() {
    use crate::node::{
        group::{Member, RunningGroup, StoragePlacement},
        Config, RunningNode,
    };
    use std::{fs, process::Command};
    const ROOT: &str = "MAKO_LATE_GROUP_INTENT";
    let config = |root: &Path| -> Config {
        serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":root.join("databases/11")},
            "owner":0, "nodes":1, "listen":mako_test_ports::address(),
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}],
            "persistence":{"directory":root,"create":true}
        }))
        .unwrap()
    };
    let start = |config| {
        RunningGroup::start(
            vec![Member {
                id: 11,
                config,
                placement: StoragePlacement::Local,
            }],
            StoragePlacement::Local,
        )
    };
    if let Some(path) = std::env::var_os(ROOT) {
        start(config(Path::new(&path))).unwrap();
        panic!("missed group intent rename");
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("group");
    let mut single = config(&root);
    let other = directory.path().join("single");
    single.persistence.as_mut().unwrap().directory = other.clone();
    let (ready, rx) = mpsc::sync_channel(1);
    let (resume, wait) = mpsc::sync_channel(1);
    let opener = thread::spawn(move || {
        PAUSE_BEFORE_DATA_LOCK.set(Some((ready, wait)));
        RunningNode::start(single).err()
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "log::startup::losing_creator_cannot_claim_a_member_of_a_new_group",
        ])
        .env(ROOT, &root)
        .env("STO_ROCKS_ADOPTION_CRASH", "intent-renamed")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(86), "{out:?}");
    let before = fs::read(root.join("GROUP.creating")).unwrap();
    resume.send(()).unwrap();
    let error = opener.join().unwrap().expect("stole a reserved member");
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
    assert_eq!(fs::read(root.join("GROUP.creating")).unwrap(), before);
    assert!(!other.exists() && !root.join("databases").exists());
    let mut retry = config(&root);
    retry.persistence.as_mut().unwrap().create = false;
    let group = start(retry).unwrap();
    assert!(group.ready());
}

#[test]
fn opaque_engine_label_cannot_hide_changed_logical_table_ids() {
    let dir = tempfile::tempdir().unwrap();
    let open = |create, table_id| {
        let log = LocalLog::new(Duration::from_secs(5)).unwrap();
        let engine = mako_storage_rocksdb::database(dir.path().join("data"), 0, true).unwrap();
        let store = Store::with_engine(0, false, log.clone(), engine).unwrap();
        let mut specs = schema().table_specs();
        specs[0].id = table_id;
        let tables = Schema::new(specs, 1, 0).unwrap();
        let mut loader = store.database.worker().unwrap();
        store
            .open(
                &mut loader,
                wire::TableKey {
                    table: table_id,
                    warehouse: 0,
                },
                1,
            )
            .unwrap();
        drop(loader);
        log.start_engine(
            raft_host::LocalConfig {
                group: 0,
                initial_state: [0; 32],
                directory: dir.path().join("log"),
                create,
                sync_writes: true,
            },
            &store,
            tables,
            b"same application".to_vec(),
        )?;
        log.shutdown();
        Ok::<(), Error>(())
    };
    open(true, 1).unwrap();
    let err = open(false, 2).expect_err("opaque label replaced logical schema");
    assert_eq!(err.code, ErrorCode::Corruption);
    assert!(err.message.contains("schema"), "{err}");
    open(false, 1).unwrap();
}
