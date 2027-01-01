#![cfg(feature = "native-storage")]
#[path = "support/test_store.rs"]
mod test_store;
use test_store::TestStore;

use mako_runtime::{
    client::Client,
    gateway_client::GatewayClient,
    migration::{Kind, TableSpec},
    node::{Config, InitialRow},
    rpc::Network,
    storage::{MemoryLog, Store},
    wire::*,
};
use std::{
    collections::BTreeMap,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "support/node_process.rs"]
mod node_process;
use node_process::Process;
#[path = "support/manager_process.rs"]
mod manager_process;

#[test]
#[cfg(feature = "logging")]
fn separate_process_migration_moves_raw_and_lazy_warehouse_tables() {
    use mako_sharding::{types::TxnId, wire as control};
    let sockets: Vec<_> = (0..2).map(|_| mako_test_ports::listener()).collect();
    let peers: BTreeMap<_, _> = sockets
        .iter()
        .enumerate()
        .map(|(owner, socket)| (owner as u32, socket.local_addr().unwrap().to_string()))
        .collect();
    let tables = vec![
        TableSpec {
            id: 1,
            name: "raw".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        },
        TableSpec {
            id: 2,
            name: "warehouse".into(),
            kind: Kind::Governed,
            warehouse: true,
            initial_owner: 0,
        },
    ];
    let manager = manager_process::Manager::start(mako_runtime::manager::Manifest {
        workers: 1,
        nodes: 2,
        tables: tables.clone(),
        warehouses_per_shard: 1,
        peers: peers.clone(),
        replica_groups: BTreeMap::new(),
        durable_shards: false,
    });
    let mut children = Vec::new();
    for (owner, socket) in sockets.into_iter().enumerate() {
        drop(socket);
        let owner = owner as u32;
        children.push(Process::spawn(Config {
            manager: Some(manager.connection.clone()),
            persistence: None,
            engine: Default::default(),
            volatile: true,
            replica_groups: BTreeMap::new(),
            owner,
            nodes: 2,
            listen: peers[&owner].clone(),
            tables: tables.clone(),
            workers: 1,
            gateway_workers: 1,
            queue_capacity: 16,
            warehouses_per_shard: 1,
            peers: peers.clone(),
            migration: true,
            replication: None,
            initial: if owner == 0 {
                vec![
                    InitialRow {
                        table: 1,
                        warehouse: 0,
                        key: b"a".to_vec(),
                        value: b"raw data".to_vec(),
                    },
                    InitialRow {
                        table: 2,
                        warehouse: 1,
                        key: b"a".to_vec(),
                        value: b"warehouse data".to_vec(),
                    },
                ]
            } else {
                Vec::new()
            },
        }));
    }
    for child in &children {
        child.wait_ready();
    }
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
    let mut gateway = GatewayClient::connect(peers[&0].clone(), Duration::from_secs(5)).unwrap();
    for (table, warehouse, name, value) in [
        (1, 0, "raw", b"raw data".as_slice()),
        (2, 1, "warehouse", b"warehouse data".as_slice()),
    ] {
        let nonce = TxnId {
            client: 500,
            sequence: table,
        };
        let (lo, hi) = if warehouse == 0 {
            (Vec::new(), None)
        } else {
            (
                1u32.to_be_bytes().to_vec(),
                Some(2u32.to_be_bytes().to_vec()),
            )
        };
        let begin = control::Begin {
            nonce,
            table_name: name.as_bytes().to_vec(),
            lo,
            hi,
            source: 0,
            destination: 1,
        };
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let output = Command::new(env!("CARGO_BIN_EXE_mako_admin"))
            .args([
                "begin",
                &manager.connection.endpoints[0],
                &nonce.client.to_string(),
                &nonce.sequence.to_string(),
                name,
                &hex(&begin.lo),
                &begin
                    .hi
                    .as_ref()
                    .map_or_else(|| "inf".to_owned(), |hi| hex(hi)),
                "0",
                "1",
                "--cluster",
                &manager.connection.cluster,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "native admin begin: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Repeating the same accepted identity through the library is idempotent.
        admin(control::ADMIN_BEGIN, control::encode_begin(&begin).unwrap());
        let deadline = Instant::now() + Duration::from_secs(20);
        while admin(control::ADMIN_POLL, control::encode_nonce(nonce).unwrap()).1 != 1 {
            assert!(Instant::now() < deadline, "migration deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = Command::new(env!("CARGO_BIN_EXE_mako_admin"))
            .args([
                "poll",
                &manager.connection.endpoints[0],
                &nonce.client.to_string(),
                &nonce.sequence.to_string(),
                "--cluster",
                &manager.connection.cluster,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "native admin poll: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8(output.stdout)
            .unwrap()
            .contains("outcome=committed"));
        let route = gateway
            .resolve(RouteRequest {
                table: Some(table),
                name: None,
                warehouse,
                key: b"a".to_vec(),
            })
            .unwrap();
        assert_eq!(route.owner, 1);
        assert_eq!(
            gateway.get(route.clone(), b"a").unwrap().as_deref(),
            Some(value)
        );
        gateway.put(route.clone(), b"a", b"after move").unwrap();
        assert_eq!(
            gateway.get(route, b"a").unwrap().as_deref(),
            Some(b"after move".as_slice())
        );
    }
    for child in &mut children {
        child.stop();
    }
}

fn target(owner: u32) -> Target {
    Target {
        owner,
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

#[test]
fn separate_process_clocks_commit_and_abort_through_native_srpc() {
    let mut child = Process::start(Config {
        manager: None,
        persistence: None,
        engine: Default::default(),
        volatile: true,
        replica_groups: BTreeMap::new(),
        owner: 1,
        nodes: 2,
        listen: mako_test_ports::address(),
        tables: vec![TableSpec {
            id: 1,
            name: "rows".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 1,
        }],
        workers: 1,
        gateway_workers: 1,
        queue_capacity: 16,
        warehouses_per_shard: 0,
        peers: BTreeMap::new(),
        migration: false,
        replication: None,
        initial: Vec::new(),
    });
    let mut gateway =
        GatewayClient::connect(child.address.clone(), Duration::from_secs(5)).unwrap();
    // Advance only the other process's clock before the distributed transaction.
    for index in 0u32..40 {
        gateway
            .put(target(1), b"ahead", &index.to_be_bytes())
            .unwrap();
    }
    let store = TestStore(Store::new(0, false, Arc::new(MemoryLog::new(0))).unwrap());
    let mut worker = store.database.worker().unwrap();
    store.open(&mut worker, target(0).access.table, 1).unwrap();
    let mut client = Client::new(
        Arc::new(Network::default()),
        BTreeMap::from([(1, child.address.clone())]),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let previous = client
        .run(store.clone(), &mut worker, |tx| {
            let ahead = tx.scan(
                &target(1),
                Bound::Included(b"ahead".to_vec()),
                Bound::Included(b"ahead".to_vec()),
                false,
                1,
            )?;
            tx.mutate(&target(0), Mutation::Put, b"local", b"committed")?;
            tx.mutate(&target(1), Mutation::Put, b"remote", b"committed")?;
            Ok(ahead[0].commit_time)
        })
        .unwrap();
    client
        .run(store.clone(), &mut worker, |tx| {
            let local = tx.scan(&target(0), Bound::Unbounded, Bound::Unbounded, false, 8)?;
            let remote = tx.scan(
                &target(1),
                Bound::Included(b"remote".to_vec()),
                Bound::Unbounded,
                false,
                8,
            )?;
            assert_eq!(local[0].value, b"committed");
            assert_eq!(remote[0].value, b"committed");
            assert_eq!(local[0].commit_time, remote[0].commit_time);
            assert!(
                local[0].commit_time.timestamp() > previous.timestamp(),
                "remote clock must participate in timestamp selection"
            );
            Ok(())
        })
        .unwrap();
    let failed: Result<()> = client.run(store.clone(), &mut worker, |tx| {
        tx.mutate(&target(0), Mutation::Put, b"local", b"abort")?;
        tx.mutate(&target(1), Mutation::Put, b"remote", b"abort")?;
        tx.get(&target(1), b"remote")?;
        Err(Error::new(
            ErrorCode::Invalid,
            "body rejected after remote locks",
        ))
    });
    assert_eq!(failed.unwrap_err().code, ErrorCode::Invalid);
    client
        .run(store.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target(0), b"local")?.as_deref(),
                Some(b"committed".as_slice())
            );
            assert_eq!(
                tx.get(&target(1), b"remote")?.as_deref(),
                Some(b"committed".as_slice())
            );
            tx.mutate(&target(1), Mutation::Put, b"remote", b"after abort")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        gateway.get(target(1), b"remote").unwrap().as_deref(),
        Some(b"after abort".as_slice())
    );
    child.stop();
}

#[test]
#[cfg(feature = "replication")]
fn replicated_server_recovers_rows_in_a_fresh_process() {
    replicated_server_recovers_rows_in_a_fresh_process_engine(false);
}
#[test]
#[cfg(all(feature = "replication", feature = "rocksdb-engine"))]
fn rocksdb_replicated_server_recovers_rows_in_a_fresh_process() {
    replicated_server_recovers_rows_in_a_fresh_process_engine(true);
}
#[cfg(feature = "replication")]
fn replicated_server_recovers_rows_in_a_fresh_process_engine(rocks: bool) {
    use mako_runtime::node::{ReplicaConfig, ReplicaPeer};
    use mako_sharding::gateway as core;
    let root = tempfile::tempdir().unwrap();
    let raft_address = mako_test_ports::address();
    let mut config = Config {
        manager: None,
        persistence: None,
        engine: if rocks {
            mako_runtime::node::EngineConfig::RocksDb {
                history: Default::default(),
                directory: root.path().join("data"),
                masstree: false,
            }
        } else {
            Default::default()
        },
        volatile: false,
        replica_groups: BTreeMap::new(),
        owner: 0,
        nodes: 1,
        listen: mako_test_ports::address(),
        tables: vec![TableSpec {
            id: 1,
            name: "rows".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        workers: 1,
        gateway_workers: 1,
        queue_capacity: 16,
        warehouses_per_shard: 0,
        peers: BTreeMap::new(),
        migration: false,
        initial: Vec::new(),
        replication: Some(ReplicaConfig {
            promotion: Default::default(),
            group: 40,
            id: 1,
            address: None,
            listen: raft_address.clone(),
            peers: vec![ReplicaPeer {
                id: 1,
                address: raft_address,
                endpoint: String::new(),
            }],
            directory: root.path().to_owned(),
            create: true,
            sync_writes: true,
        }),
    };
    let mut first = Process::start(config.clone());
    let mut client =
        GatewayClient::connect(first.address.clone(), Duration::from_secs(10)).unwrap();
    client.put(target(0), b"a", b"durable").unwrap();
    client.put(target(0), b"deleted", b"temporary").unwrap();
    assert!(client.remove(target(0), b"deleted").unwrap());
    let network = Network::default();
    let call = |address: &str, token, request: &GatewayRequest| match network
        .call(
            address,
            Message::NumberedGateway {
                request: request.clone(),
                token,
                acknowledged: 0,
            },
            Duration::from_secs(10),
        )
        .unwrap()
    {
        Reply::Gateway(response) => response,
        reply => panic!("gateway response: {reply:?}"),
    };
    let mut receipts = Vec::new();
    for (index, (kind, key, value)) in [
        (core::INSERT, b"inserted".as_slice(), b"original".as_slice()),
        (core::GET, b"inserted", b""),
        (core::DELETE, b"inserted", b""),
        (core::INSERT, b"a", b"must not replace"),
        (core::DELETE, b"missing", b""),
    ]
    .into_iter()
    .enumerate()
    {
        let session = GatewayClient::connect(first.address.clone(), Duration::from_secs(10))
            .unwrap()
            .session_id()
            .unwrap();
        let request = GatewayRequest {
            client: session.id,
            sequence: 1,
            session: 0,
            kind,
            target: Some(target(0)),
            key: key.to_vec(),
            value: value.to_vec(),
            forwarded: false,
        };
        let response = call(&first.address, session.token, &request);
        assert_eq!(response.outcome, core::COMMITTED);
        assert_eq!(response.op_result, index < 3);
        if kind == core::GET {
            assert_eq!(response.value, b"original");
        }
        receipts.push((session.token, request, response));
    }
    client
        .put(target(0), b"inserted", b"new generation")
        .unwrap();
    // SIGKILL exercises committed WAL recovery, without graceful host shutdown.
    first.crash();
    drop(first);
    config.replication.as_mut().unwrap().create = false;
    // Use a fresh endpoint so the receipt lookup cannot reuse the killed connection.
    config.listen = mako_test_ports::address();
    let mut recovered = Process::start(config);
    let mut client =
        GatewayClient::connect(recovered.address.clone(), Duration::from_secs(10)).unwrap();
    assert_eq!(
        client.get(target(0), b"a").unwrap().as_deref(),
        Some(b"durable".as_slice())
    );
    assert_eq!(client.get(target(0), b"deleted").unwrap(), None);
    for (token, request, expected) in &receipts {
        let mut expected = expected.clone();
        if request.kind == core::GET {
            // Only mutations recover the old response. The same read after
            // SIGKILL sees the subsequently committed generation.
            expected.value = b"new generation".to_vec();
        }
        assert_eq!(call(&recovered.address, *token, request), expected);
    }
    assert_eq!(
        client.get(target(0), b"inserted").unwrap().as_deref(),
        Some(b"new generation".as_slice())
    );
    let (token, mut changed) = (receipts[0].0, receipts[0].1.clone());
    changed.value = b"changed request".to_vec();
    assert_ne!(
        call(&recovered.address, token, &changed).outcome,
        core::COMMITTED
    );
    client.put(target(0), b"a", b"after recovery").unwrap();
    assert_eq!(
        client.get(target(0), b"a").unwrap().as_deref(),
        Some(b"after recovery".as_slice())
    );
    recovered.stop();
}

#[test]
#[cfg(feature = "replication")]
fn local_disk_server_recovers_rows_and_receipts_after_sigkill_without_raft() {
    local_disk_server_recovers_rows_and_receipts_after_sigkill_without_raft_engine(false);
}
#[test]
#[cfg(all(feature = "replication", feature = "rocksdb-engine"))]
fn rocksdb_local_disk_server_recovers_rows_and_receipts_after_sigkill_without_raft() {
    local_disk_server_recovers_rows_and_receipts_after_sigkill_without_raft_engine(true);
}
#[cfg(feature = "replication")]
fn local_disk_server_recovers_rows_and_receipts_after_sigkill_without_raft_engine(rocks: bool) {
    use mako_runtime::node::PersistenceConfig;
    use mako_sharding::gateway as core;
    let root = tempfile::tempdir().unwrap();
    let mut config = Config {
        manager: None,
        owner: 0,
        nodes: 1,
        listen: mako_test_ports::address(),
        tables: vec![TableSpec {
            id: 1,
            name: "rows".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        workers: 1,
        gateway_workers: 1,
        queue_capacity: 16,
        warehouses_per_shard: 0,
        peers: BTreeMap::new(),
        migration: false,
        initial: Vec::new(),
        replication: None,
        replica_groups: BTreeMap::new(),
        engine: if rocks {
            mako_runtime::node::EngineConfig::RocksDb {
                history: Default::default(),
                directory: root.path().join("data"),
                masstree: false,
            }
        } else {
            Default::default()
        },
        volatile: false,
        persistence: Some(PersistenceConfig {
            directory: root.path().to_owned(),
            create: true,
            sync_writes: true,
        }),
    };
    let mut server = Process::start(config.clone());
    let session = GatewayClient::connect(server.address.clone(), Duration::from_secs(5))
        .unwrap()
        .session_id()
        .unwrap();
    let request = GatewayRequest {
        client: session.id,
        sequence: 1,
        session: 0,
        kind: core::INSERT,
        target: Some(target(0)),
        key: b"row".to_vec(),
        value: b"original".to_vec(),
        forwarded: false,
    };
    let network = Network::default();
    let expected = match network
        .call(
            &server.address,
            Message::NumberedGateway {
                request: request.clone(),
                token: session.token,
                acknowledged: 0,
            },
            Duration::from_secs(5),
        )
        .unwrap()
    {
        Reply::Gateway(reply) => reply,
        reply => panic!("insert response: {reply:?}"),
    };
    assert_eq!(expected.outcome, core::COMMITTED);
    assert!(expected.op_result);
    let mut client =
        GatewayClient::connect(server.address.clone(), Duration::from_secs(5)).unwrap();
    client.put(target(0), b"row", b"later value").unwrap();
    let checkpoint = std::process::Command::new(env!("CARGO_BIN_EXE_mako_admin"))
        .args(["checkpoint", &server.address, "0"])
        .output()
        .unwrap();
    assert!(
        checkpoint.status.success(),
        "{}",
        String::from_utf8_lossy(&checkpoint.stderr)
    );
    assert!(!root.path().join("rows").exists());
    assert!(root.path().join("log/checkpoints").is_dir());
    server.crash();
    drop(server);
    config.persistence.as_mut().unwrap().create = false;
    config.listen = mako_test_ports::address();
    let mut recovered = Process::start(config);
    match network
        .call(
            &recovered.address,
            Message::NumberedGateway {
                request,
                token: session.token,
                acknowledged: 0,
            },
            Duration::from_secs(5),
        )
        .unwrap()
    {
        Reply::Gateway(reply) => assert_eq!(reply, expected),
        reply => panic!("receipt response: {reply:?}"),
    }
    let mut client =
        GatewayClient::connect(recovered.address.clone(), Duration::from_secs(5)).unwrap();
    assert_eq!(
        client.get(target(0), b"row").unwrap().as_deref(),
        Some(b"later value".as_slice())
    );
    recovered.stop();
}
