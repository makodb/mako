#![cfg(feature = "rocksdb-engine")]
use mako_rocksdb::{
    Direction, ErrorKind, IteratorMode, Options, Outcome, ReadOptions, TransactionId, WriteBatch,
    DB,
};
use mako_runtime::{
    migration::{Kind, TableSpec},
    node::{Config, EngineConfig, PersistenceConfig, ReplicaConfig, ReplicaPeer, RunningNode},
    rpc::Network,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

#[path = "../../mako-runtime/tests/support/manager_process.rs"]
mod manager_process;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "mako-rocks-api-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "preserving failed RocksDB API fixture at {}",
                self.0.display()
            );
            return;
        }
        let _ = std::fs::remove_dir_all(&self.0);
        let mut control = self.0.as_os_str().to_owned();
        control.push(".mako");
        let _ = std::fs::remove_dir_all(std::path::PathBuf::from(control));
    }
}
fn options(masstree: bool) -> Options {
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_masstree(masstree);
    options.set_max_transactions(2);
    options
}
fn open(root: &Path, masstree: bool) -> DB {
    DB::open_cf(&options(masstree), root, ["other", "default"]).unwrap()
}

fn open_config(cfg: Config) -> DB {
    let db = DB::open_config(cfg).unwrap();
    db.wait_ready(Duration::from_secs(20)).unwrap();
    db
}

#[test]
fn rocks_crud_conflicts_ranges_and_reopen() {
    basics(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_crud_conflicts_ranges_and_reopen() {
    basics(true);
}
fn basics(masstree: bool) {
    let root = Directory::new();
    transaction_contract(|| open(&root.0, masstree));
}

#[test]
fn one_shard_raft_rocks_uses_the_same_transaction_contract() {
    replicated_basics(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn one_shard_raft_masstree_uses_the_same_transaction_contract() {
    replicated_basics(true);
}
fn replicated_basics(masstree: bool) {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, masstree, true);
    transaction_contract(|| {
        let db = open_config(cfg.clone());
        cfg.replication.as_mut().unwrap().create = false;
        db
    });
}

// The service contract belongs to the main runtime at either shard count.
// Local and Raft logs must preserve identical atomicity, conflict and reopen behavior.
fn transaction_contract(mut reopen: impl FnMut() -> DB) {
    let db = reopen();
    let cf = db.cf_handle("other").unwrap();
    let tx = db.transaction();
    tx.put(b"", b"").unwrap();
    tx.put(b"a\0", b"one").unwrap();
    tx.put(b"a\xff", b"two").unwrap();
    tx.put_cf(cf, b"key", b"other").unwrap();
    assert_eq!(tx.get(b"a\0").unwrap(), Some(b"one".to_vec()));
    assert_eq!(db.get(b"a\0").unwrap(), None);
    let id = tx.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::Busy);
    tx.commit().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(db.get_cf(cf, b"key").unwrap(), Some(b"other".to_vec()));
    db.delete(b"missing").unwrap();
    let tx = db.transaction();
    tx.put(b"drop", b"never").unwrap();
    drop(tx);
    assert_eq!(db.get(b"drop").unwrap(), None);
    let tx = db.transaction();
    tx.put(b"rollback", b"never").unwrap();
    tx.rollback().unwrap();
    tx.put(b"rolled-back-reuse", b"yes").unwrap();
    tx.commit().unwrap();
    assert_eq!(db.get(b"rollback").unwrap(), None);
    let mut batch = WriteBatch::default();
    batch.put(b"a\0", b"replace");
    batch.delete(b"a\xff");
    batch.put_cf(cf, b"key", b"updated");
    db.write(batch).unwrap();
    let mut bounds = ReadOptions::default();
    bounds.set_iterate_lower_bound(b"a".to_vec());
    bounds.set_iterate_upper_bound(b"b".to_vec());
    let rows: Vec<_> = db
        .iterator_opt(IteratorMode::From(b"b", Direction::Reverse), bounds)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [(b"a\0".as_slice().into(), b"replace".as_slice().into())]
    );
    let tx = db.transaction();
    tx.get_for_update(b"absent", true).unwrap();
    db.put(b"absent", b"conflict").unwrap();
    tx.put(b"should-not-exist", b"x").unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(db.get(b"should-not-exist").unwrap(), None);
    let tx = db.transaction();
    let _: Vec<_> = tx
        .iterator(IteratorMode::Start)
        .collect::<Result<_, _>>()
        .unwrap();
    db.put(b"phantom", b"x").unwrap();
    tx.put(b"range-must-abort", b"x").unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
    let tx = db.transaction();
    tx.put(b"send", b"across threads").unwrap();
    std::thread::scope(|scope| scope.spawn(move || tx.commit().unwrap()).join().unwrap());
    assert_eq!(db.get(b"send").unwrap(), Some(b"across threads".to_vec()));
    drop(db);
    let db = reopen();
    assert_eq!(db.get(b"a\0").unwrap(), Some(b"replace".to_vec()));
    assert_eq!(db.get(b"a\xff").unwrap(), None);
    assert_eq!(db.get(b"range-must-abort").unwrap(), None);
    assert_eq!(
        db.get_cf(db.cf_handle("other").unwrap(), b"key").unwrap(),
        Some(b"updated".to_vec())
    );
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
}

#[test]
fn bounded_lanes_recover_after_drop_and_invalid_requests() {
    let root = Directory::new();
    let db = open(&root.0, false);
    let first = db.transaction();
    first.get(b"x").unwrap();
    let second = db.transaction();
    second.get(b"x").unwrap();
    assert_eq!(db.get(b"x").unwrap_err().kind(), ErrorKind::Busy);
    drop(first);
    db.put(b"x", b"value").unwrap();
    drop(second);
    let tx = db.transaction();
    tx.put(b"a", b"never").unwrap();
    assert!(tx
        .put(vec![0; sto_core::limits::MAX_KEY + 1], b"too long")
        .is_err());
    assert!(tx.commit().is_err());
    assert_eq!(db.get(b"a").unwrap(), None);
}
#[test]
fn open_options_and_schema_mismatches_fail_explicitly() {
    let root = Directory::new();
    assert!(DB::open(&Options::default(), &root.0).is_err());
    drop(open(&root.0, false));
    let mut opts = options(false);
    opts.set_error_if_exists(true);
    assert!(DB::open_cf(&opts, &root.0, ["other"]).is_err());
    assert!(DB::open(&options(false), &root.0).is_err());
    let db = open(&root.0, false);
    drop(db);
    let foreign = Directory::new();
    std::fs::write(foreign.0.join("CURRENT"), b"ordinary RocksDB").unwrap();
    assert!(DB::open_default(&foreign.0).is_err());
    assert_eq!(
        std::fs::read(foreign.0.join("CURRENT")).unwrap(),
        b"ordinary RocksDB"
    );
}

fn addresses(n: usize) -> Vec<String> {
    // These ports are reserved from ephemeral connections in the build runner.
    // bind(:0) can otherwise allocate a future listener as an outgoing socket.
    static NEXT: AtomicU64 = AtomicU64::new(41000);
    let mut sockets = Vec::new();
    while sockets.len() < n {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(port < 64000);
        if let Ok(socket) = std::net::TcpListener::bind(("127.0.0.1", port as u16)) {
            sockets.push(socket);
        }
    }
    sockets
        .iter()
        .map(|s| s.local_addr().unwrap().to_string())
        .collect()
}

fn config(
    root: &Path,
    owner: u32,
    peers: &BTreeMap<u32, String>,
    masstree: bool,
    raft: bool,
) -> Config {
    let directory = root.join(format!("node-{owner}"));
    let mut cfg = Config {
        manager: None,
        engine: EngineConfig::RocksDb {
            directory: directory.join("data"),
            masstree,
        },
        owner,
        nodes: peers.len() as u32,
        listen: peers[&owner].clone(),
        tables: vec![
            TableSpec {
                id: 1,
                name: "default".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            },
            TableSpec {
                id: 2,
                name: "other".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: peers.len() as u32 - 1,
            },
        ],
        workers: 2,
        gateway_workers: 1,
        queue_capacity: 64,
        warehouses_per_shard: 0,
        peers: peers.clone(),
        migration: false,
        initial: vec![],
        replication: None,
        persistence: Some(PersistenceConfig {
            directory: directory.clone(),
            create: true,
            sync_writes: true,
        }),
        volatile: false,
        replica_groups: BTreeMap::new(),
    };
    if raft {
        let address = addresses(1).remove(0);
        cfg.persistence = None;
        cfg.replication = Some(ReplicaConfig {
            group: 700 + owner as u64,
            id: 1,
            address: None,
            listen: address.clone(),
            peers: vec![ReplicaPeer { id: 1, address, endpoint: String::new() }],
            directory,
            create: true,
            sync_writes: true,
        });
    }
    cfg
}
struct Peer {
    child: Child,
    ready: PathBuf,
}
impl Peer {
    fn spawn(cfg: &Config, root: &Path, mode: &str) -> Self {
        let ready = root.join(format!("ready-{}-{mode}", cfg.owner));
        let _ = std::fs::remove_file(&ready);
        let log =
            std::fs::File::create(root.join(format!("peer-{}-{mode}.log", cfg.owner))).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["peer_child", "--exact", "--nocapture"])
            .env("MAKO_ROCKS_API_CHILD", mode)
            .env("MAKO_ROCKS_API_CONFIG", serde_json::to_string(cfg).unwrap())
            .env("MAKO_ROCKS_API_READY", &ready)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self { child, ready }
    }
    fn wait_ready(&mut self) {
        let peer = self;
        let end = Instant::now() + Duration::from_secs(30);
        while !peer.ready.exists() {
            assert!(peer.child.try_wait().unwrap().is_none(), "peer exited");
            assert!(Instant::now() < end, "peer startup deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn start(cfg: &Config, root: &Path, mode: &str) -> Self {
        let mut peer = Self::spawn(cfg, root, mode);
        peer.wait_ready();
        peer
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[test]
fn peer_child() {
    let Ok(mode) = std::env::var("MAKO_ROCKS_API_CHILD") else {
        return;
    };
    let cfg: Config =
        serde_json::from_str(&std::env::var("MAKO_ROCKS_API_CONFIG").unwrap()).unwrap();
    let ready = std::env::var("MAKO_ROCKS_API_READY").unwrap();
    if mode == "facade" || mode == "large-facade" {
        let db = open_config(cfg);
        let tx = db.transaction();
        tx.put(b"crash", b"committed").unwrap();
        if mode == "large-facade" {
            tx.put(b"large", vec![0xa5; sto_core::limits::MAX_VALUE])
                .unwrap();
        }
        tx.put_cf(db.cf_handle("other").unwrap(), b"other", b"durable")
            .unwrap();
        let id = tx.transaction_id().unwrap();
        tx.commit().unwrap();
        std::fs::write(ready, serde_json::to_vec(&id).unwrap()).unwrap();
        loop {
            std::thread::park();
        }
    }
    let node = RunningNode::start(cfg).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !node.ready() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::write(ready, b"ready").unwrap();
    loop {
        std::thread::park();
    }
}

#[test]
fn distributed_rocks_transactions_and_remote_conflicts() {
    distributed(false, false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn distributed_mixed_transactions_and_remote_conflicts() {
    distributed(true, false);
}
#[test]
fn distributed_replicated_transactions() {
    distributed(false, true);
}
fn distributed(masstree: bool, raft: bool) {
    let root = Directory::new();
    let peers: BTreeMap<_, _> = addresses(2)
        .into_iter()
        .enumerate()
        .map(|(i, a)| (i as u32, a))
        .collect();
    let remote = config(&root.0, 1, &peers, false, raft);
    let _peer = Peer::start(&remote, &root.0, "node");
    let db = open_config(config(&root.0, 0, &peers, masstree, raft));
    let cf = db.cf_handle("other").unwrap();
    let tx = db.transaction();
    tx.put(b"local", b"one").unwrap();
    tx.put_cf(cf, b"remote", b"two").unwrap();
    tx.commit().unwrap();
    assert_eq!(db.get_cf(cf, b"remote").unwrap(), Some(b"two".to_vec()));
    let historical = db.snapshot();
    let tx = db.transaction();
    tx.get_cf(cf, b"remote").unwrap();
    db.put_cf(cf, b"remote", b"changed").unwrap();
    tx.put(b"local", b"must abort").unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(db.get(b"local").unwrap(), Some(b"one".to_vec()));
    let mut batch = WriteBatch::default();
    batch.put(b"local", b"batch");
    batch.put_cf(cf, b"remote", b"batch");
    db.write(batch).unwrap();
    assert_eq!(db.get_cf(cf, b"remote").unwrap(), Some(b"batch".to_vec()));
    assert_eq!(
        historical.get_cf(cf, b"remote").unwrap(),
        Some(b"two".to_vec())
    );
    assert_eq!(historical.get(b"local").unwrap(), Some(b"one".to_vec()));
}
#[test]
fn local_crash_and_saved_identity_resolution() {
    crash(false, false);
}
#[test]
fn replicated_crash_and_saved_identity_resolution() {
    crash(false, true);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_crash_reopens_direct_rocks_with_same_api() {
    crash(true, false);
}
fn crash(masstree: bool, raft: bool) {
    crash_payload(masstree, raft, false);
}
fn crash_payload(masstree: bool, raft: bool, large: bool) {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, masstree, raft);
    let peer = Peer::start(&cfg, &root.0, if large { "large-facade" } else { "facade" });
    let id: TransactionId = serde_json::from_slice(&std::fs::read(&peer.ready).unwrap()).unwrap();
    drop(peer);
    cfg.engine = EngineConfig::RocksDb {
        directory: root.0.join("node-0/data"),
        masstree: false,
    };
    if let Some(p) = cfg.persistence.as_mut() {
        p.create = false;
    }
    if let Some(p) = cfg.replication.as_mut() {
        p.create = false;
    }
    let db = open_config(cfg);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(db.get(b"crash").unwrap(), Some(b"committed".to_vec()));
    if large {
        assert_eq!(
            db.get(b"large").unwrap().unwrap(),
            vec![0xa5; sto_core::limits::MAX_VALUE]
        );
    }
    assert_eq!(
        db.get_cf(db.cf_handle("other").unwrap(), b"other").unwrap(),
        Some(b"durable".to_vec())
    );
}

// Migration encodings and policies are already tested independently. This case
// proves that the API follows the runtime's routes for points and range scans.
#[test]
fn migration_routes_points_and_scans_through_the_same_api() {
    migration_contract(false);
}
#[test]
fn adopted_native_rows_migrate_through_the_same_transaction_api() {
    migration_contract(true);
}
fn migration_contract(adopt: bool) {
    migration_values(adopt, false);
}
fn migration_values(adopt: bool, large: bool) {
    use mako_sharding::{types::TxnId, wire as control};
    let root = Directory::new();
    let stays = if large {
        vec![3; 1024 * 1024]
    } else {
        b"stays".to_vec()
    };
    let moves = if large {
        vec![4; sto_core::limits::MAX_VALUE]
    } else {
        b"moves".to_vec()
    };
    let local_value = if large {
        vec![5; 1024 * 1024]
    } else {
        b"local".to_vec()
    };
    let remote_value = if large {
        vec![6; sto_core::limits::MAX_VALUE]
    } else {
        b"remote".to_vec()
    };
    let peers: BTreeMap<_, _> = addresses(2)
        .into_iter()
        .enumerate()
        .map(|(i, a)| (i as u32, a))
        .collect();
    let mut remote = config(&root.0, 1, &peers, false, false);
    remote.migration = true;
    let manager = manager_process::Manager::for_node(&remote);
    remote.manager = Some(manager.connection.clone());
    let mut peer = Peer::spawn(&remote, &root.0, "node");
    let mut local = config(&root.0, 0, &peers, false, false);
    local.migration = true;
    local.manager = Some(manager.connection.clone());
    if adopt {
        let EngineConfig::RocksDb { directory, .. } = &local.engine else {
            unreachable!()
        };
        std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
        let mut opts = rocksdb::Options::default();
        opts.create_if_missing(true);
        opts.create_missing_column_families(true);
        let raw = rocksdb::DB::open_cf(&opts, directory, ["default", "other"]).unwrap();
        raw.put(b"a", &stays).unwrap();
        raw.put(b"z", &moves).unwrap();
    }
    let EngineConfig::RocksDb {
        directory: source_directory,
        ..
    } = &local.engine
    else {
        unreachable!()
    };
    let source_directory = source_directory.clone();
    let db = open_config(local);
    peer.wait_ready();
    if !adopt {
        db.put(b"a", &stays).unwrap();
        db.put(b"z", &moves).unwrap();
    }
    assert_eq!(db.get(b"z").unwrap(), Some(moves.clone()));
    let before_migration = db.snapshot();
    assert_eq!(before_migration.get(b"z").unwrap(), Some(moves.clone()));
    let network = Network::default();
    let admin = |operation, payload: Vec<u8>| {
        control::decode_outcome(
            &manager
                .connection
                .call(&network, operation, &payload)
                .unwrap(),
        )
        .unwrap()
    };
    let nonce = TxnId {
        client: 901,
        sequence: 1,
    };
    admin(
        control::ADMIN_BEGIN,
        control::encode_begin(&control::Begin {
            nonce,
            table_name: b"default".to_vec(),
            lo: b"m".to_vec(),
            hi: None,
            source: 0,
            destination: 1,
        })
        .unwrap(),
    );
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let (_, outcome) = admin(control::ADMIN_POLL, control::encode_nonce(nonce).unwrap());
        if outcome == 1 {
            break;
        }
        assert_eq!(outcome, 0);
        if Instant::now() >= end {
            let page = mako_runtime::manager::inspection::Page {
                after: 0,
                limit: 10,
            };
            let status = manager.call(
                mako_runtime::manager::inspection::MIGRATIONS,
                &mako_runtime::wire::encode(&page).unwrap(),
            );
            panic!(
                "migration deadline: {:?}",
                mako_runtime::wire::decode::<mako_runtime::manager::inspection::MigrationPage>(
                    &status
                )
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        before_migration.get(b"z").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(db.get(b"z").unwrap(), Some(moves.clone()));
    let tx = db.transaction();
    tx.put(b"a", &local_value).unwrap();
    tx.put(b"z", &remote_value).unwrap();
    tx.commit().unwrap();
    let rows: Vec<_> = db
        .iterator(IteratorMode::Start)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (b"a".as_slice().into(), local_value.as_slice().into()),
            (b"z".as_slice().into(), remote_value.as_slice().into())
        ]
    );
    let reverse: Vec<_> = db
        .iterator(IteratorMode::End)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(reverse, rows.into_iter().rev().collect::<Vec<_>>());
    drop(db);
    // A retained closed migration node must not retain the metadata worker's
    // database. Reopening also proves shutdown released the native file lock.
    let native = rocksdb::DB::open_cf(
        &rocksdb::Options::default(),
        &source_directory,
        rocksdb::DB::list_cf(&rocksdb::Options::default(), &source_directory).unwrap(),
    )
    .unwrap();
    assert_eq!(native.get(b"a").unwrap(), Some(local_value));
    assert_eq!(native.get(b"z").unwrap(), None);
}

#[test]
fn replicated_facade_keeps_followers_open_and_resolves_after_failover() {
    replicated_failover(false, false);
}
#[test]
fn adopted_native_data_survives_replicated_failover() {
    replicated_failover(true, false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn adopted_native_data_survives_masstree_replicated_failover() {
    replicated_failover(true, true);
}
fn replicated_failover(adopt: bool, masstree: bool) {
    failover_value(adopt, masstree, b"saved".to_vec());
}
fn failover_value(adopt: bool, masstree: bool, value: Vec<u8>) {
    let root = Directory::new();
    let apps = addresses(3);
    let rafts = addresses(3);
    let members: Vec<_> = rafts
        .iter()
        .enumerate()
        .map(|(i, a)| ReplicaPeer {
            id: i as u16 + 1,
            address: a.clone(),
            endpoint: apps[i].clone(),
        })
        .collect();
    let mut replicas = Vec::new();
    for i in 0..3 {
        let mut cfg = config(
            &root.0,
            0,
            &BTreeMap::from([(0, apps[i].clone())]),
            false,
            false,
        );
        let directory = root.0.join(format!("replica-{i}"));
        cfg.engine = EngineConfig::RocksDb {
            directory: directory.join("data"),
            masstree,
        };
        if adopt {
            std::fs::create_dir_all(&directory).unwrap();
            native_fixture(&directory.join("data"));
        }
        cfg.persistence = None;
        cfg.replication = Some(ReplicaConfig {
            group: 777,
            id: i as u16 + 1,
            address: None,
            listen: rafts[i].clone(),
            peers: members.clone(),
            directory,
            create: true,
            sync_writes: true,
        });
        cfg.replica_groups.insert(
            0,
            mako_runtime::wire::ReplicaSet {
                group: 777,
                endpoints: apps.clone(),
            },
        );
        replicas.push(Some(DB::open_config(cfg).unwrap()));
    }
    let leader = |replicas: &Vec<Option<DB>>| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(i) = replicas
                .iter()
                .position(|db| db.as_ref().is_some_and(DB::ready))
            {
                return i;
            }
            assert!(Instant::now() < end, "leader readiness deadline");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let first = leader(&replicas);
    let db = replicas[first].as_ref().unwrap();
    if adopt {
        assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"original".to_vec()));
    }
    let tx = db.transaction();
    tx.put(b"failover", &value).unwrap();
    let id = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    drop(replicas[first].take());
    let next = leader(&replicas);
    assert_ne!(first, next);
    let db = replicas[next].as_ref().unwrap();
    if adopt {
        assert_eq!(
            db.get_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
                .unwrap(),
            Some(b"second family".to_vec())
        );
    }
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(db.get(b"failover").unwrap(), Some(value));
}

fn native_fixture(path: &Path) {
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(true);
    opts.create_missing_column_families(true);
    let db = rocksdb::DBWithThreadMode::<rocksdb::SingleThreaded>::open_cf(
        &opts,
        path,
        ["default", "other"],
    )
    .unwrap();
    db.put(b"", b"empty").unwrap();
    db.put(b"a\0\xff", b"original").unwrap();
    db.put_cf(db.cf_handle("other").unwrap(), b"a\0\xff", b"second family")
        .unwrap();
    db.flush().unwrap();
}
fn adopted_round_trip(masstree: bool) {
    let root = Directory::new();
    native_fixture(&root.0);
    let db = open(&root.0.join(""), masstree);
    assert_eq!(db.get(b"").unwrap(), Some(b"empty".to_vec()));
    assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"original".to_vec()));
    let snapshot = db.snapshot();
    let tx = db.transaction();
    tx.put(b"a\0\xff", b"changed").unwrap();
    tx.delete_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(
        snapshot.get(b"a\0\xff").unwrap(),
        Some(b"original".to_vec())
    );
    assert_eq!(
        snapshot
            .get_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
            .unwrap(),
        Some(b"second family".to_vec())
    );
    drop(snapshot);
    drop(db);
    // Switch engines over the same native format and recover any committed gap.
    let db = open(&root.0, false);
    assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"changed".to_vec()));
    assert_eq!(
        db.get_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
            .unwrap(),
        None
    );
    drop(db);
    let native = rocksdb::DBWithThreadMode::<rocksdb::SingleThreaded>::open_cf_for_read_only(
        &rocksdb::Options::default(),
        &root.0,
        ["default", "other"],
        false,
    )
    .unwrap();
    assert_eq!(native.get(b"").unwrap(), Some(b"empty".to_vec()));
    assert_eq!(native.get(b"a\0\xff").unwrap(), Some(b"changed".to_vec()));
    assert_eq!(
        native
            .get_cf(native.cf_handle("other").unwrap(), b"a\0\xff")
            .unwrap(),
        None
    );
    assert_eq!(native.iterator(rocksdb::IteratorMode::Start).count(), 2);
}
#[test]
fn adopt_native_rocksdb_and_read_back_with_upstream() {
    adopted_round_trip(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn adopt_native_rocksdb_with_masstree_then_switch_to_direct() {
    adopted_round_trip(true);
}
#[test]
fn adopted_database_never_recreates_a_lost_transaction_log() {
    let root = Directory::new();
    native_fixture(&root.0);
    drop(open(&root.0, false));
    let mut control = root.0.as_os_str().to_owned();
    control.push(".mako");
    let control = PathBuf::from(control);
    std::fs::rename(control.join("node/log"), control.join("saved-log")).unwrap();
    assert!(DB::open_cf(&options(false), &root.0, ["other"]).is_err());
    assert!(!control.join("node/log").exists());
}

#[test]
fn adopted_local_seed_rejects_a_foreign_log_and_reopens() {
    adopted_reopen(false);
}
#[test]
fn adopted_raft_seed_survives_engine_reopen() {
    adopted_reopen(true);
}
fn adopted_reopen(raft: bool) {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, "127.0.0.1:0".into())]);
    let cfg = config(&root.0, 0, &peers, false, raft);
    let EngineConfig::RocksDb { directory, .. } = &cfg.engine else {
        unreachable!()
    };
    std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
    native_fixture(directory);
    let db = open_config(cfg.clone());
    assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"original".to_vec()));
    db.put(b"committed", b"after adoption").unwrap();
    drop(db);
    if !raft {
        let other = root.0.join("other-seed");
        native_fixture(&other);
        let raw = rocksdb::DB::open_cf(&rocksdb::Options::default(), &other, ["default", "other"])
            .unwrap();
        raw.put(b"a\0\xff", b"different seed").unwrap();
        drop(raw);
        let mut wrong = cfg.clone();
        wrong.engine = EngineConfig::RocksDb {
            directory: other,
            masstree: false,
        };
        let error = DB::open_config(wrong)
            .err()
            .expect("foreign seed must fail");
        assert!(error.to_string().contains("authority"), "{error}");
        let mut reopen = cfg.clone();
        reopen.persistence.as_mut().unwrap().create = false;
        let db = open_config(reopen);
        assert_eq!(
            db.get(b"committed").unwrap(),
            Some(b"after adoption".to_vec())
        );
        drop(db);
    }
    let mut reopened = cfg;
    if let Some(c) = &mut reopened.persistence {
        c.create = false;
    }
    if let Some(c) = &mut reopened.replication {
        c.create = false;
    }
    let EngineConfig::RocksDb { masstree, .. } = &mut reopened.engine else {
        unreachable!()
    };
    *masstree = cfg!(feature = "masstree-engine");
    let db = open_config(reopened);
    assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"original".to_vec()));
    assert_eq!(
        db.get(b"committed").unwrap(),
        Some(b"after adoption".to_vec())
    );
    assert_eq!(
        db.get_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
            .unwrap(),
        Some(b"second family".to_vec())
    );
}

#[test]
fn native_custom_comparator_is_rejected_without_adopting() {
    let root = Directory::new();
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(true);
    opts.set_comparator("reverse-test", Box::new(|a, b| b.cmp(a)));
    let native = rocksdb::DB::open(&opts, &root.0).unwrap();
    native.put(b"key", b"value").unwrap();
    drop(native);
    assert!(DB::open_default(&root.0).is_err());
    assert!(!root.0.symlink_metadata().unwrap().file_type().is_symlink());
    let native = rocksdb::DB::open(&opts, &root.0).unwrap();
    assert_eq!(native.get(b"key").unwrap(), Some(b"value".to_vec()));
}

#[test]
fn managed_shard_resumes_interrupted_native_adoption() {
    use std::os::unix::process::ExitStatusExt;
    const CHILD: &str = "MAKO_MANAGED_ADOPTION";
    if let Some(saved) = std::env::var_os(CHILD) {
        let (path, address, connection): (PathBuf, String, mako_runtime::manager::Connection) =
            serde_json::from_str(saved.to_str().unwrap()).unwrap();
        let _db = DB::open_shard(&options(false), path, 0, address, connection).unwrap();
        panic!("missed managed adoption cut");
    }
    let root = Directory::new();
    native_fixture(&root.0);
    let address = addresses(1).pop().unwrap();
    let cfg = config(
        &root.0,
        0,
        &BTreeMap::from([(0, address.clone())]),
        false,
        false,
    );
    let mut manager = manager_process::Manager::for_node(&cfg);
    let saved = serde_json::to_string(&(&root.0, &address, &manager.connection)).unwrap();
    for point in ["renamed-source", "bootstrap.first", "before-remove"] {
        let raft = point == "bootstrap.first";
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "managed_shard_resumes_interrupted_native_adoption",
                "--nocapture",
            ])
            .env(CHILD, &saved)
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
            assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("crash point bootstrap.first"));
        } else {
            assert_eq!(output.status.code(), Some(86), "{point}: {output:?}");
        }
    }
    let db = DB::open_shard(
        &options(false),
        &root.0,
        0,
        address,
        manager.connection.clone(),
    )
    .unwrap();
    db.wait_ready(Duration::from_secs(20)).unwrap();
    assert_eq!(db.get(b"a\0\xff").unwrap().unwrap(), b"original");
    assert_eq!(
        db.get_cf(db.cf_handle("other").unwrap(), b"a\0\xff")
            .unwrap()
            .unwrap(),
        b"second family"
    );
    db.put(b"managed", b"ready").unwrap();
    drop(db);
    manager.stop();
}

#[test]
fn managed_api_adopts_native_rocksdb_and_survives_manager_restart() {
    let root = Directory::new();
    native_fixture(&root.0);
    let address = addresses(1).pop().unwrap();
    let cfg = config(
        &root.0,
        0,
        &BTreeMap::from([(0, address.clone())]),
        false,
        false,
    );
    let mut manager = manager_process::Manager::for_node(&cfg);
    let db = DB::open_shard(
        &options(false),
        &root.0,
        0,
        address,
        manager.connection.clone(),
    )
    .unwrap();
    db.wait_ready(Duration::from_secs(20)).unwrap();
    assert_eq!(db.get(b"a\0\xff").unwrap(), Some(b"original".to_vec()));
    manager.crash();
    db.put(b"managed", b"available without manager").unwrap();
    manager.restart();
    assert_eq!(
        db.get(b"managed").unwrap(),
        Some(b"available without manager".to_vec())
    );
    drop(db);
    manager.stop();
    let native = rocksdb::DB::open_cf_for_read_only(
        &rocksdb::Options::default(),
        &root.0,
        ["default", "other"],
        false,
    )
    .unwrap();
    assert_eq!(
        native.get(b"managed").unwrap(),
        Some(b"available without manager".to_vec())
    );
}

#[test]
fn embedded_shards_discover_new_members_and_hold_removal_until_transactions_finish() {
    use mako_runtime::manager::registry::{core, Action, Change};
    use mako_sharding::{types::TxnId, wire as control};
    let root = Directory::new();
    let addresses = addresses(2);
    let cfg = config(
        &root.0,
        0,
        &BTreeMap::from([(0, addresses[0].clone())]),
        false,
        false,
    );
    let mut manager = manager_process::Manager::for_node(&cfg);
    let change = |sequence, action| Change {
        client: 992,
        sequence,
        expected_version: manager.connection.registry().unwrap().version,
        action,
    };
    let source = DB::open_shard(
        &options(false),
        root.0.join("source"),
        0,
        addresses[0].clone(),
        manager.connection.clone(),
    )
    .unwrap();
    source.wait_ready(Duration::from_secs(20)).unwrap();
    source.put(b"key", b"seed").unwrap();
    manager
        .connection
        .change(&change(
            1,
            Action::Add {
                id: 1,
                endpoint: addresses[1].clone(),
                replicas: None,
            },
        ))
        .unwrap();
    let destination = DB::open_shard(
        &options(false),
        root.0.join("destination"),
        1,
        addresses[1].clone(),
        manager.connection.clone(),
    )
    .unwrap();
    destination.wait_ready(Duration::from_secs(20)).unwrap();
    assert!(
        destination.transaction().get(b"key").is_err(),
        "joining shard cannot coordinate"
    );
    manager
        .connection
        .change(&change(2, Action::Activate(1)))
        .unwrap();
    let retained = source.transaction();
    assert_eq!(retained.get(b"key").unwrap(), Some(b"seed".to_vec()));
    manager
        .connection
        .change(&change(3, Action::Drain(0)))
        .unwrap();
    assert!(source.transaction().get(b"key").is_err());
    // A transaction on shard 1 can still use shard 0 as a participant. Gateway
    // single-key forwarding instead asks the owner to coordinate and is closed.
    assert_eq!(destination.get(b"key").unwrap(), Some(b"seed".to_vec()));
    retained.rollback().unwrap();
    drop(retained);
    for (i, table) in ["default", "other"].iter().enumerate() {
        let nonce = TxnId {
            client: 993,
            sequence: i as u64,
        };
        manager.call(
            control::ADMIN_BEGIN,
            &control::encode_begin(&control::Begin {
                nonce,
                table_name: table.as_bytes().to_vec(),
                lo: Vec::new(),
                hi: None,
                source: 0,
                destination: 1,
            })
            .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, outcome) = control::decode_outcome(
                &manager.call(control::ADMIN_POLL, &control::encode_nonce(nonce).unwrap()),
            )
            .unwrap();
            if outcome == 1 {
                break;
            }
            assert_eq!(outcome, 0);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let remove = change(4, Action::Remove(0));
    manager.connection.change(&remove).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !manager.connection.change(&remove).unwrap().complete {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        manager.connection.registry().unwrap().phase(0),
        core::REMOVED
    );
    assert_eq!(destination.get(b"key").unwrap(), Some(b"seed".to_vec()));
    drop(source);
    drop(destination);
    manager.stop();
}

#[path = "native/large_values.rs"]
mod large_values;

#[test]
fn rocks_read_only_snapshots_retain_versions() {
    snapshot_contract(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_read_only_snapshots_retain_versions() {
    snapshot_contract(true);
}
fn snapshot_contract(masstree: bool) {
    let root = Directory::new();
    let db = open(&root.0, masstree);
    let cf = db.cf_handle("other").unwrap();
    db.put(b"a\0", b"old").unwrap();
    db.put(b"z", b"last").unwrap();
    db.put_cf(cf, b"k", b"cf-old").unwrap();
    let snapshot = db.snapshot();
    let boundary = snapshot.timestamp().unwrap();
    let private = db.transaction();
    private.put(b"private", b"not committed").unwrap();
    assert_eq!(db.snapshot().get(b"private").unwrap(), None);
    private.rollback().unwrap();
    drop(private);
    db.put(b"a\0", b"new").unwrap();
    db.delete(b"z").unwrap();
    db.put(b"b", b"inserted").unwrap();
    db.delete_cf(cf, b"k").unwrap();
    assert_eq!(snapshot.get(b"a\0").unwrap(), Some(b"old".to_vec()));
    assert_eq!(snapshot.get(b"z").unwrap(), Some(b"last".to_vec()));
    assert_eq!(snapshot.get(b"b").unwrap(), None);
    assert_eq!(snapshot.get_cf(cf, b"k").unwrap(), Some(b"cf-old".to_vec()));
    let mut iter = snapshot.raw_iterator();
    iter.seek_for_prev(b"zz");
    assert_eq!(iter.key(), Some(b"z".as_slice()));
    iter.prev();
    assert_eq!(iter.value(), Some(b"old".as_slice()));
    iter.prev();
    assert!(!iter.valid());
    iter.status().unwrap();
    let mut read = ReadOptions::default();
    read.set_snapshot(&snapshot);
    drop(snapshot);
    assert_eq!(db.get_opt(b"z", &read).unwrap(), Some(b"last".to_vec()));
    // The options own their boundary, but it cannot be reused on another DB.
    drop(db);
    let db = open(&root.0, cfg!(feature = "masstree-engine") && !masstree);
    assert_eq!(db.get(b"a\0").unwrap(), Some(b"new".to_vec()));
    assert_eq!(
        db.get_opt(b"z", &read).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert!(db.snapshot().timestamp().unwrap() > boundary);
}

#[test]
fn rocks_raw_iterator_pages_large_ranges_and_values() {
    paged_raw(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_raw_iterator_pages_large_ranges_and_values() {
    paged_raw(true);
}
fn paged_raw(masstree: bool) {
    let root = Directory::new();
    let db = open(&root.0, masstree);
    let mut batch = WriteBatch::default();
    for n in 0u32..10_000 {
        batch.put(n.to_be_bytes(), n.to_be_bytes());
    }
    db.write(batch).unwrap();
    let mut raw = db.raw_iterator();
    raw.seek_to_first();
    for n in 0u32..10_000 {
        assert_eq!(raw.key(), Some(n.to_be_bytes().as_slice()));
        raw.next();
    }
    assert!(!raw.valid());
    raw.status().unwrap();
    raw.seek_to_last();
    for n in (0u32..10_000).rev() {
        assert_eq!(raw.key(), Some(n.to_be_bytes().as_slice()));
        raw.prev();
    }
    assert!(!raw.valid());
    raw.status().unwrap();
    let long = vec![
        255;
        if masstree {
            1024
        } else {
            mako_rocksdb::MAX_KEY_BYTES
        }
    ];
    db.put(&long, b"last").unwrap();
    let mut raw = db.raw_iterator();
    raw.seek(&long);
    assert_eq!(raw.key(), Some(long.as_slice()));
    raw.next();
    assert!(!raw.valid());
    raw.status().unwrap();
    raw.seek_for_prev(&long);
    assert_eq!(raw.key(), Some(long.as_slice()));
    let cf = db.cf_handle("other").unwrap();
    let value = vec![71; 12 * 1024 * 1024];
    for n in 0u8..3 {
        db.put_cf(cf, [n], &value).unwrap();
    }
    let mut raw = db.raw_iterator_cf(cf);
    raw.seek_to_first();
    for n in 0u8..3 {
        assert_eq!(raw.key(), Some([n].as_slice()));
        assert_eq!(raw.value().unwrap().len(), value.len());
        raw.next();
    }
    assert!(!raw.valid());
    raw.status().unwrap();
    assert!(db
        .property_int_value("rocksdb.background-errors")
        .unwrap()
        .is_some());
    assert_eq!(
        db.property_int_value("mako.nonexistent.property").unwrap(),
        None
    );
}
