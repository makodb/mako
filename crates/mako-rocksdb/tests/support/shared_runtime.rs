//! Cross-interface ownership tests, run by the native fresh-process suite.
use super::{addresses, config, Directory};
use mako_kv::{runtime::RuntimeBackend, Backend};
use mako_rocksdb::{ErrorKind, DB};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

#[test]
fn rocks_omits_sql_tables_and_preserves_arbitrary_binary_keys() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[1].access = mako_runtime::migration::TableAccess::Sql;
    let backend = Arc::new(RuntimeBackend::open_config(cfg.clone()).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    let rocks = DB::from_runtime_backend(backend.clone()).unwrap();
    assert!(rocks.cf_handle("default").is_some());
    assert!(rocks.cf_handle("other").is_none());
    rocks.put(b"MKSQL\x01\0\xff", b"raw value").unwrap();
    let mut sql = backend.begin_sql(2).unwrap();
    sql.put(2, b"MKSQL\x01\0\xff", b"SQL value").unwrap();
    sql.commit().unwrap();
    assert_eq!(
        rocks.get(b"MKSQL\x01\0\xff").unwrap().unwrap(),
        b"raw value"
    );
    assert_eq!(
        backend
            .begin()
            .unwrap()
            .delete(2, b"MKSQL\x01\0\xff")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    drop(rocks);
    drop(backend);
    cfg.persistence.as_mut().unwrap().create = false;
    let backend = Arc::new(RuntimeBackend::open_config(cfg).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    let rocks = DB::from_runtime_backend(backend.clone()).unwrap();
    assert!(rocks.cf_handle("other").is_none());
    assert_eq!(
        rocks.get(b"MKSQL\x01\0\xff").unwrap().unwrap(),
        b"raw value"
    );
    let mut sql = backend.begin_sql(2).unwrap();
    assert_eq!(
        sql.get(2, b"MKSQL\x01\0\xff").unwrap().unwrap(),
        b"SQL value"
    );
    sql.commit().unwrap();
}

#[test]
fn rocks_requires_a_raw_default_before_starting_storage() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[0].access = mako_runtime::migration::TableAccess::Sql;
    assert!(matches!(DB::open_config(cfg), Err(e) if e.kind() == ErrorKind::InvalidArgument));
    assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn kv_and_rocks_share_conflicts_and_session_owned_runtime_lifetime() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    let backend = Arc::new(RuntimeBackend::open_config(cfg.clone()).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    let first = DB::from_runtime_backend(backend.clone()).unwrap();
    let second = DB::from_runtime_backend(backend.clone()).unwrap();

    let mut raw = backend.begin().unwrap();
    raw.put(1, b"shared", b"kv").unwrap();
    assert_eq!(first.get(b"shared").unwrap(), None);
    raw.commit().unwrap();
    assert_eq!(second.get(b"shared").unwrap(), Some(b"kv".to_vec()));

    let mut raw = backend.begin().unwrap();
    assert_eq!(raw.get(1, b"shared").unwrap(), Some(b"kv".to_vec()));
    first.put(b"shared", b"rocks").unwrap();
    assert_eq!(raw.commit().unwrap_err().kind(), ErrorKind::Busy);

    let mut surviving = backend.begin().unwrap();
    drop(first);
    drop(second);
    drop(backend);
    assert_eq!(
        surviving.get(1, b"shared").unwrap(),
        Some(b"rocks".to_vec())
    );
    surviving.put(1, b"last-owner", b"committed").unwrap();
    surviving.commit().unwrap();

    cfg.persistence.as_mut().unwrap().create = false;
    let reopened = DB::open_config(cfg).unwrap();
    reopened.wait_ready(Duration::from_secs(20)).unwrap();
    assert_eq!(
        reopened.get(b"last-owner").unwrap(),
        Some(b"committed".to_vec())
    );
}

#[test]
fn kv_tables_do_not_require_rocks_default_column_family() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[0].name = "sql_records".into();
    let backend = Arc::new(RuntimeBackend::open_config(cfg).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    assert!(matches!(DB::from_runtime_backend(backend.clone()), Err(e)
        if e.kind() == ErrorKind::InvalidArgument));
    let mut raw = backend.begin().unwrap();
    raw.put(1, b"record", b"value").unwrap();
    raw.commit().unwrap();
    let mut raw = backend.begin().unwrap();
    assert_eq!(raw.get(1, b"record").unwrap(), Some(b"value".to_vec()));
    raw.commit().unwrap();
}

#[test]
fn rocks_schema_validation_precedes_runtime_storage_startup() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[0].name = "sql_records".into();
    assert!(matches!(DB::open_config(cfg), Err(e)
        if e.kind() == ErrorKind::InvalidArgument));
    assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn retained_kv_view_holds_migration_until_read_only_completion() {
    use super::{manager_process, Peer};
    use mako_runtime::rpc::Network;
    use mako_sharding::{
        runtime::runtime,
        types::{Status, TxnId},
        wire as control,
    };
    use std::time::Instant;

    let root = Directory::new();
    let peers: BTreeMap<_, _> = addresses(2)
        .into_iter()
        .enumerate()
        .map(|(owner, address)| (owner as u32, address))
        .collect();
    let mut remote = config(&root.0, 1, &peers, false, false);
    remote.migration = true;
    let manager = manager_process::Manager::for_node(&remote);
    remote.manager = Some(manager.connection.clone());
    let mut peer = Peer::spawn(&remote, &root.0, "node");
    let mut local = config(&root.0, 0, &peers, false, false);
    local.migration = true;
    local.manager = Some(manager.connection.clone());
    let backend = RuntimeBackend::open_config(local).unwrap();
    backend.wait_ready(Duration::from_secs(30)).unwrap();
    peer.wait_ready();
    let mut seed = backend.begin().unwrap();
    seed.put(1, b"a", b"stays").unwrap();
    seed.put(1, b"z", b"moves").unwrap();
    seed.commit().unwrap();
    let mut reader = backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(1, b"z").unwrap(), Some(b"moves".to_vec()));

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
        client: 903,
        sequence: 1,
    };
    let grant = runtime().route(1, b"z").unwrap();
    let (generation, _) = admin(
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
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if runtime()
            .node(0)
            .unwrap()
            .admission_view()
            .unwrap()
            .point(1, b"z", grant)
            == Status::Retry
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "migration never froze fresh source admission"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        admin(control::ADMIN_POLL, control::encode_nonce(nonce).unwrap()),
        (generation, 0)
    );
    // The view retains its original admission and bytes while fresh accesses
    // are frozen. Read-only completion must release every captured shard pin.
    assert_eq!(reader.get(1, b"z").unwrap(), Some(b"moves".to_vec()));
    reader.commit().unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let (saved_generation, outcome) =
            admin(control::ADMIN_POLL, control::encode_nonce(nonce).unwrap());
        assert_eq!(saved_generation, generation);
        if outcome == 1 {
            break;
        }
        assert_eq!(outcome, 0, "migration aborted");
        assert!(
            Instant::now() < deadline,
            "read-only completion did not release migration pins"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(runtime().route(1, b"z").unwrap().grant.owner, 1);
    let mut fresh = backend.begin().unwrap();
    fresh.capture_read_view().unwrap();
    let rows = fresh
        .scan(
            1,
            mako_kv::Bound::Unbounded,
            mako_kv::Bound::Unbounded,
            false,
            10,
        )
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (row.key.as_slice(), row.value.as_slice()))
            .collect::<Vec<_>>(),
        vec![(&b"a"[..], &b"stays"[..]), (&b"z"[..], &b"moves"[..])]
    );
    fresh.commit().unwrap();
}

#[test]
fn retained_kv_view_refuses_to_follow_a_new_raft_leader() {
    use mako_runtime::{
        node::{EngineConfig, ReplicaConfig, ReplicaPeer},
        wire::ReplicaSet,
    };
    use std::time::Instant;

    let root = Directory::new();
    let apps = addresses(4);
    let rafts = addresses(3);
    let members: Vec<_> = rafts
        .iter()
        .enumerate()
        .map(|(index, address)| ReplicaPeer {
            id: index as u16 + 1,
            address: address.clone(),
        })
        .collect();
    let group = ReplicaSet {
        group: 778,
        endpoints: apps[1..].to_vec(),
    };
    let mut replicas = Vec::new();
    for index in 0..3 {
        let peers = BTreeMap::from([(0, apps[0].clone()), (1, apps[index + 1].clone())]);
        let mut cfg = config(&root.0, 1, &peers, false, false);
        let directory = root.0.join(format!("replica-{index}"));
        cfg.engine = EngineConfig::RocksDb {
            directory: directory.join("data"),
            masstree: false,
        };
        cfg.persistence = None;
        cfg.replication = Some(ReplicaConfig {
            group: group.group,
            id: index as u16 + 1,
            listen: rafts[index].clone(),
            peers: members.clone(),
            directory,
            create: true,
            sync_writes: true,
        });
        cfg.replica_groups.insert(1, group.clone());
        replicas.push(Some(RuntimeBackend::open_config(cfg).unwrap()));
    }
    let leader = |replicas: &[Option<RuntimeBackend>]| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(index) = replicas
                .iter()
                .position(|node| node.as_ref().is_some_and(Backend::ready))
            {
                return index;
            }
            assert!(
                Instant::now() < deadline,
                "Raft authority readiness deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let first = leader(&replicas);
    let peers = BTreeMap::from([(0, apps[0].clone()), (1, apps[first + 1].clone())]);
    let mut local = config(&root.0, 0, &peers, false, false);
    local.replica_groups.insert(1, group);
    let backend = RuntimeBackend::open_config(local).unwrap();
    backend.wait_ready(Duration::from_secs(30)).unwrap();
    let mut seed = backend.begin().unwrap();
    seed.put(1, b"a", b"local").unwrap();
    seed.put(2, b"b", b"old").unwrap();
    seed.commit().unwrap();
    let mut reader = backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(2, b"b").unwrap(), Some(b"old".to_vec()));
    let reader_id = reader.id();

    // The coordinator survives. Its remote view belonged to this exact leader,
    // and must not be rebound to the successor's newly opened storage snapshot.
    drop(replicas[first].take());
    let next = leader(&replicas);
    assert_ne!(first, next);
    assert!(reader.get(2, b"b").is_err());
    assert!(reader.capture_read_view().is_err());
    reader.rollback().unwrap();

    let mut writer = backend.begin().unwrap();
    assert_eq!(writer.id().worker, reader_id.worker);
    assert_eq!(writer.get(2, b"b").unwrap(), Some(b"old".to_vec()));
    writer.put(2, b"b", b"new").unwrap();
    writer.commit().unwrap();
    let mut fresh = backend.begin().unwrap();
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.get(1, b"a").unwrap(), Some(b"local".to_vec()));
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
}
