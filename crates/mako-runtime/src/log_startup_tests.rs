//! Exercise the last fallible steps of opening a live host and a shard.
use super::*;
use crate::{
    gateway,
    migration::{Kind, TableSpec},
    receiver::RunningShard,
    rpc::Network,
};
use mako_storage_api as api;
use std::{cell::Cell, net::TcpListener, thread};

fn schema() -> Arc<Schema> {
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
        RunningNode::start(serde_json::from_value(serde_json::json!({
            "engine": {"kind":"rocksdb", "directory":root.join("data")},
            "persistence": {"directory":root, "create":create, "sync_writes":false},
            "owner":0, "nodes":1, "listen":"127.0.0.1:0",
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
    }
    drop(open(root, false).unwrap());
    assert!(!root.join("data.mako/ADOPTING").exists());
    std::fs::rename(root.join("log"), root.join("saved")).unwrap();
    assert_eq!(open(root, true).err().unwrap().code, ErrorCode::Corruption);
    assert!(!root.join("log").exists());
}

#[test]
fn failed_replica_start_releases_leases_with_retained_store() {
    let dir = tempfile::tempdir().unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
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
            "127.0.0.1:0",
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
        Ok::<_, Error>((store, log))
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
            .propose(1, wire::encode(&command).unwrap())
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
        let mut journal = JournalInspection::local(&cfg, &placement, &id).unwrap();
        journal.plan_open(false, &id, cut.index, true).unwrap();
        journal
    };
    let open = |journal: JournalInspection| {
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
