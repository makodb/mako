#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]
use mako_runtime::{
    gateway_client::GatewayClient,
    manager::Connection,
    migration::{Kind, TableSpec},
    node::{Config, EngineConfig, PersistenceConfig},
    rpc::Network,
    wire::{ReplicaSet, RouteRequest},
};
use std::{collections::BTreeMap, time::Duration};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
#[path = "support/manager_process.rs"]
mod manager_process;
#[path = "support/node_process.rs"]
mod node_process;
fn configs(root: &std::path::Path) -> Vec<Config> {
    let sockets: Vec<_> = (0..2).map(|_| manager_process::listener()).collect();
    let peers: BTreeMap<_, _> = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| (i as u32, s.local_addr().unwrap().to_string()))
        .collect();
    (0..2)
        .map(|owner| Config {
            manager: None,
            owner,
            nodes: 2,
            listen: peers[&owner].clone(),
            tables: vec![TableSpec {
                id: 1,
                name: "default".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            }],
            engine: EngineConfig::RocksDb {
                history: Default::default(),
                directory: root.join(format!("data-{owner}")),
                masstree: false,
            },
            workers: 1,
            gateway_workers: 1,
            queue_capacity: 16,
            warehouses_per_shard: 0,
            peers: peers.clone(),
            migration: true,
            initial: Vec::new(),
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: root.join(format!("node-{owner}")),
                create: true,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::<u32, ReplicaSet>::new(),
        })
        .collect()
}
#[test]
fn separate_manager_restart_and_outage_preserve_transactions_and_routing() {
    let root = tempfile::tempdir().unwrap();
    let mut configs = configs(root.path());
    let mut manager = manager_process::Manager::for_node(&configs[0]);
    for cfg in &mut configs {
        cfg.manager = Some(manager.connection.clone());
    }
    let mut nodes: Vec<_> = configs
        .into_iter()
        .map(node_process::Process::spawn)
        .collect();
    for node in &nodes {
        node.wait_ready();
    }
    let mut client =
        GatewayClient::connect(nodes[0].address.clone(), Duration::from_secs(5)).unwrap();
    let route = client
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"key".to_vec(),
        })
        .unwrap();
    client.put(route.clone(), b"key", b"before").unwrap();
    manager.crash();
    assert_eq!(
        client.get(route.clone(), b"key").unwrap().as_deref(),
        Some(b"before".as_slice())
    );
    client.put(route.clone(), b"key", b"during outage").unwrap();
    manager.restart();
    assert_eq!(
        client.get(route, b"key").unwrap().as_deref(),
        Some(b"during outage".as_slice())
    );
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    assert_eq!(manager.connection.discover().unwrap().nodes, 2);
    let wrong = Connection {
        cluster: "another-cluster".into(),
        endpoints: manager.connection.endpoints.clone(),
    };
    assert!(wrong
        .call(&Network::default(), mako_runtime::manager::DISCOVER, &[])
        .is_err());
    for node in &mut nodes {
        node.stop();
    }
    manager.stop();
}

#[test]
#[cfg(feature = "test-hooks")]
fn replicated_manager_fences_partitioned_leader_and_recovers_checkpoint() {
    use mako_runtime::manager::{Config, Replication};
    use mako_runtime::node::ReplicaPeer;
    let root = tempfile::tempdir().unwrap();
    let apps: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let rafts: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let peers: Vec<_> = rafts
        .iter()
        .enumerate()
        .map(|(i, a)| ReplicaPeer {
            id: i as u16 + 1,
            address: a.clone(),
            endpoint: apps[i].clone(),
        })
        .collect();
    let mut data = configs(root.path());
    let manifest = mako_runtime::manager::Manifest {
        workers: data[0].workers,
        nodes: 2,
        tables: data[0].tables.clone(),
        warehouses_per_shard: 0,
        peers: data[0].peers.clone(),
        replica_groups: BTreeMap::new(),
        durable_shards: true,
    };
    let marker = root.path().join("decision-committed");
    let mut configs: Vec<_> = (0..3)
        .map(|i| Config {
            cluster: "manager-quorum".into(),
            listen: apps[i].clone(),
            directory: root.path().join(format!("manager-{i}")),
            create: true,
            manifest: manifest.clone(),
            replication: Some(Replication {
                promotion: Default::default(),
                group: 987,
                id: i as u16 + 1,
                listen: rafts[i].clone(),
                peers: peers.clone(),
            }),
        })
        .collect();
    let mut children: Vec<_> = configs
        .iter()
        .map(|c| {
            manager_process::spawn_listening_with_env(
                c,
                &[
                    ("MAKO_TEST_MIGRATION_PAUSE", "decision-committed"),
                    ("MAKO_TEST_MIGRATION_MARKER", marker.to_str().unwrap()),
                ],
            )
        })
        .collect();
    let network = Network::default();
    let connection = |i: usize| Connection {
        cluster: "manager-quorum".into(),
        endpoints: vec![apps[i].clone()],
    };
    let leader = |excluded: Option<usize>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            for i in 0..3 {
                if Some(i) != excluded
                    && connection(i)
                        .call(&network, mako_runtime::manager::DISCOVER, &[])
                        .is_ok()
                {
                    return i;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "manager election deadline"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let first = leader(None);
    use mako_runtime::manager::registry::{Action, Change};
    let addition = Change {
        client: 333,
        sequence: 1,
        expected_version: 0,
        action: Action::Add {
            id: 2,
            endpoint: "127.0.0.1:49001".into(),
            replicas: Some(ReplicaSet {
                group: 888,
                endpoints: vec![
                    "127.0.0.1:49001".into(),
                    "127.0.0.1:49002".into(),
                    "127.0.0.1:49003".into(),
                ],
            }),
        },
    };
    let added = connection(first).change(&addition).unwrap();
    let registry = connection(first).registry().unwrap();
    for cfg in &mut data {
        cfg.manager = Some(Connection {
            cluster: "manager-quorum".into(),
            endpoints: apps.clone(),
        });
    }
    let mut nodes: Vec<_> = data.into_iter().map(node_process::Process::spawn).collect();
    for node in &nodes {
        node.wait_ready();
    }
    let mut client =
        GatewayClient::connect(nodes[0].address.clone(), Duration::from_secs(5)).unwrap();
    let route = client
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"key".to_vec(),
        })
        .unwrap();
    client.put(route, b"key", b"committed migration").unwrap();
    use mako_sharding::{types::TxnId, wire as control};
    let nonce = TxnId {
        client: 70,
        sequence: 1,
    };
    connection(first)
        .call(
            &network,
            control::ADMIN_BEGIN,
            &control::encode_begin(&control::Begin {
                nonce,
                table_name: b"default".to_vec(),
                lo: Vec::new(),
                hi: None,
                source: 0,
                destination: 1,
            })
            .unwrap(),
        )
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !marker.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "saved manager decision deadline"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let snapshot = connection(first)
        .call(&network, control::SNAPSHOT, &[])
        .unwrap();
    connection(first)
        .call(&network, mako_runtime::manager::CHECKPOINT, &[])
        .unwrap();
    connection(first)
        .call(&network, 202, &mako_runtime::wire::encode(&true).unwrap())
        .unwrap();
    let second = leader(Some(first));
    assert_ne!(first, second);
    assert_eq!(connection(second).registry().unwrap(), registry);
    assert_eq!(connection(second).change(&addition).unwrap(), added);
    assert!(connection(first)
        .change(&Change {
            client: 333,
            sequence: 2,
            expected_version: 1,
            action: Action::Drain(0)
        })
        .is_err());
    assert!(
        connection(first)
            .call(&network, mako_runtime::manager::DISCOVER, &[])
            .is_err(),
        "isolated old leader cannot serve authority"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        use mako_runtime::manager::inspection;
        let bytes = connection(first)
            .call(&network, inspection::STATUS, &[])
            .unwrap();
        let status: inspection::Status = mako_runtime::wire::decode(&bytes).unwrap();
        assert!(!status.ready, "{status:?}");
        if !status.healthy {
            assert!(
                status.failure.is_none(),
                "isolation is recoverable: {status:?}"
            );
            assert!(
                status
                    .stalled
                    .as_deref()
                    .is_some_and(|s| s.contains("majority")),
                "{status:?}"
            );
            assert!(
                status.contact_age_ms.is_some_and(|ms| ms >= 9_000),
                "{status:?}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{status:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        connection(second)
            .call(&network, mako_sharding::wire::SNAPSHOT, &[])
            .unwrap(),
        snapshot
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let bytes = connection(second)
            .call(
                &network,
                control::ADMIN_POLL,
                &control::encode_nonce(nonce).unwrap(),
            )
            .unwrap();
        let (_, outcome) = control::decode_outcome(&bytes).unwrap();
        if outcome == 1 {
            break;
        }
        assert_eq!(outcome, 0, "saved manager Commit cannot become Abort");
        assert!(
            std::time::Instant::now() < deadline,
            "manager migration recovery deadline"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let route = client
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"key".to_vec(),
        })
        .unwrap();
    assert_eq!(route.owner, 1);
    assert_eq!(
        client.get(route, b"key").unwrap().as_deref(),
        Some(b"committed migration".as_slice())
    );
    connection(second)
        .call(&network, mako_runtime::manager::CHECKPOINT, &[])
        .unwrap();
    for child in &mut children {
        child.kill().unwrap();
        let _ = child.wait();
    }
    for config in &mut configs {
        config.create = false;
    }
    children = configs
        .iter()
        .map(manager_process::spawn_listening)
        .collect();
    let recovered = leader(None);
    assert_eq!(connection(recovered).registry().unwrap(), registry);
    assert_eq!(connection(recovered).change(&addition).unwrap(), added);
    assert_eq!(
        connection(recovered)
            .call(&network, mako_sharding::wire::SNAPSHOT, &[])
            .unwrap(),
        snapshot
    );
    let bytes = connection(recovered)
        .call(
            &network,
            control::ADMIN_POLL,
            &control::encode_nonce(nonce).unwrap(),
        )
        .unwrap();
    assert_eq!(control::decode_outcome(&bytes).unwrap().1, 1);
    for node in &mut nodes {
        node.stop();
    }
    for child in &mut children {
        child.stdin.take();
    }
    for child in &mut children {
        assert!(child.wait().unwrap().success());
    }
}

fn wait_registry(mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "registry progress deadline"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn registry_grows_a_live_shard_migrates_drains_retires_and_recovers() {
    use mako_runtime::manager::registry::{core, Action, Change};
    use mako_sharding::{types::TxnId, wire as control};
    let root = tempfile::tempdir().unwrap();
    let mut data = configs(root.path());
    data[0].nodes = 1;
    data[0].warehouses_per_shard = 1;
    data[0].tables.push(TableSpec {
        id: 2,
        name: "warehouses".into(),
        kind: Kind::Governed,
        warehouse: true,
        initial_owner: 0,
    });
    data[0].peers.retain(|&id, _| id == 0);
    let mut manager = manager_process::Manager::for_node(&data[0]);
    for config in &mut data {
        config.manager = Some(manager.connection.clone());
    }
    let mut source = node_process::Process::start(data[0].clone());
    let mut client =
        GatewayClient::connect(source.address.clone(), Duration::from_secs(5)).unwrap();
    let request = |key: &[u8]| RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: key.to_vec(),
    };
    for key in [b"a", b"z"] {
        let route = client.resolve(request(key)).unwrap();
        client.put(route, key, b"original").unwrap();
    }
    let warehouse_request = RouteRequest {
        table: Some(2),
        name: None,
        warehouse: 1,
        key: b"row".to_vec(),
    };
    let route = client.resolve(warehouse_request.clone()).unwrap();
    client.put(route, b"row", b"existing warehouse").unwrap();
    let change = |sequence, version, action| Change {
        client: 88,
        sequence,
        expected_version: version,
        action,
    };
    let add = change(
        1,
        0,
        Action::Add {
            id: 1,
            endpoint: data[1].listen.clone(),
            replicas: None,
        },
    );
    assert!(manager.connection.change(&add).unwrap().complete);
    assert_eq!(manager.connection.change(&add).unwrap().version, 1);
    let mut conflicting = add.clone();
    conflicting.action = Action::Drain(0);
    assert!(manager.connection.change(&conflicting).is_err());
    assert!(manager
        .connection
        .change(&change(2, 0, Action::Drain(0)))
        .is_err());
    assert!(
        manager
            .connection
            .change(&change(3, 1, Action::Activate(1)))
            .is_err(),
        "offline shard cannot activate"
    );
    assert!(
        manager
            .connection
            .call(
                &Network::default(),
                control::ADMIN_BEGIN,
                &control::encode_begin(&control::Begin {
                    nonce: TxnId {
                        client: 89,
                        sequence: 99
                    },
                    table_name: b"default".to_vec(),
                    lo: Vec::new(),
                    hi: None,
                    source: 0,
                    destination: 1
                })
                .unwrap()
            )
            .is_err(),
        "joining shard cannot receive a migration"
    );
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    assert_eq!(
        manager.connection.registry().unwrap().phase(1),
        core::JOINING
    );
    assert_eq!(manager.connection.change(&add).unwrap().version, 1);
    // The joining host discovers the live endpoint map and immutable one-shard
    // catalog from the manager. Its own ID is beyond that bootstrap count.
    data[1].nodes = 1;
    data[1].peers.clear();
    let mut destination = node_process::Process::start(data[1].clone());
    let mut new_client =
        GatewayClient::connect(destination.address.clone(), Duration::from_secs(5)).unwrap();
    let route = new_client.resolve(request(b"a")).unwrap();
    // The gateway may proxy to the active owner, without coordinating locally.
    assert_eq!(
        new_client.get(route, b"a").unwrap().as_deref(),
        Some(b"original".as_slice())
    );
    assert!(
        manager
            .connection
            .change(&change(3, 1, Action::Activate(1)))
            .unwrap()
            .complete
    );
    let migrate = |sequence, table: &[u8], lo: Vec<u8>, hi: Option<Vec<u8>>| {
        let nonce = TxnId {
            client: 89,
            sequence,
        };
        let payload = control::encode_begin(&control::Begin {
            nonce,
            table_name: table.to_vec(),
            lo,
            hi,
            source: 0,
            destination: 1,
        })
        .unwrap();
        manager.call(control::ADMIN_BEGIN, &payload);
        wait_registry(|| {
            control::decode_outcome(
                &manager.call(control::ADMIN_POLL, &control::encode_nonce(nonce).unwrap()),
            )
            .unwrap()
            .1 == 1
        });
    };
    migrate(1, b"default", b"m".to_vec(), None);
    // This client and its shard predate shard 1. Neither is restarted to learn it.
    wait_registry(|| client.resolve(request(b"z")).is_ok_and(|r| r.owner == 1));
    let route = client.resolve(request(b"z")).unwrap();
    client.put(route.clone(), b"z", b"dynamic peer").unwrap();
    assert_eq!(
        client.get(route, b"z").unwrap().as_deref(),
        Some(b"dynamic peer".as_slice())
    );
    assert!(
        manager
            .connection
            .change(&change(4, 2, Action::Drain(0)))
            .unwrap()
            .complete
    );
    assert!(
        manager
            .connection
            .change(&change(5, 3, Action::Remove(0)))
            .is_err(),
        "owned range prevents removal"
    );
    let route = client.resolve(request(b"a")).unwrap();
    assert!(
        client.get(route, b"a").is_err(),
        "draining cannot coordinate new work"
    );
    migrate(2, b"default", Vec::new(), Some(b"m".to_vec()));
    assert!(
        manager
            .connection
            .change(&change(5, 3, Action::Remove(0)))
            .is_err(),
        "remaining warehouse ownership prevents removal"
    );
    migrate(3, b"warehouses", Vec::new(), None);
    let route = new_client.resolve(warehouse_request).unwrap();
    assert_eq!(route.owner, 1);
    assert_eq!(
        new_client.get(route, b"row").unwrap().as_deref(),
        Some(b"existing warehouse".as_slice())
    );
    let remove = change(5, 3, Action::Remove(0));
    assert!(!manager.connection.change(&remove).unwrap().complete);
    manager.crash();
    manager.restart();
    wait_registry(|| manager.connection.change(&remove).is_ok_and(|r| r.complete));
    assert_eq!(
        manager.connection.registry().unwrap().phase(0),
        core::REMOVED
    );
    // Catalog geometry stays frozen even though the only active owner is ID 1.
    assert_eq!(manager.connection.discover().unwrap().nodes, 1);
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    let registry = manager.connection.registry().unwrap();
    assert_eq!(registry.phase(0), core::REMOVED);
    assert!(manager
        .connection
        .change(&change(
            6,
            registry.version,
            Action::Add {
                id: 0,
                endpoint: "127.0.0.1:49999".into(),
                replicas: None,
            }
        ))
        .is_err());
    assert!(
        manager
            .connection
            .change(&change(
                7,
                registry.version,
                Action::Add {
                    id: 2,
                    endpoint: source.address.clone(),
                    replicas: None,
                }
            ))
            .is_err(),
        "retired endpoints cannot identify a different shard"
    );
    source.stop();
    data[0].persistence.as_mut().unwrap().create = false;
    let mut retired = node_process::Process::start(data[0].clone());
    assert_eq!(
        manager.connection.registry().unwrap().phase(0),
        core::REMOVED
    );
    retired.stop();
    for (key, value) in [
        (b"a", b"original".as_slice()),
        (b"z", b"dynamic peer".as_slice()),
    ] {
        let route = new_client.resolve(request(key)).unwrap();
        assert_eq!(route.owner, 1);
        assert_eq!(new_client.get(route, key).unwrap().as_deref(), Some(value));
    }
    // Registry inspection through the supported CLI produces usable JSON.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mako_admin"))
        .args([
            "registry",
            &manager.connection.endpoints[0],
            "--cluster",
            &manager.connection.cluster,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(listing["version"], registry.version);
    destination.stop();
    manager.stop();
}

#[test]
fn newly_registered_replica_group_recovers_after_leader_loss() {
    use mako_runtime::{
        manager::registry::{Action, Change},
        node::{ReplicaConfig, ReplicaPeer},
        wire::ReplicaSet,
    };
    use mako_sharding::{types::TxnId, wire as control};
    let root = tempfile::tempdir().unwrap();
    let mut data = configs(root.path());
    data[0].nodes = 1;
    data[0].peers.retain(|&id, _| id == 0);
    let mut manager = manager_process::Manager::for_node(&data[0]);
    data[0].manager = Some(manager.connection.clone());
    let mut source = node_process::Process::start(data[0].clone());
    let mut client =
        GatewayClient::connect(source.address.clone(), Duration::from_secs(5)).unwrap();
    let request = RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: b"key".to_vec(),
    };
    let route = client.resolve(request.clone()).unwrap();
    client.put(route, b"key", b"replicated addition").unwrap();
    let endpoints: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let rafts: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let group = ReplicaSet {
        group: 771,
        endpoints: endpoints.clone(),
    };
    manager
        .connection
        .change(&Change {
            client: 92,
            sequence: 1,
            expected_version: 0,
            action: Action::Add {
                id: 1,
                endpoint: endpoints[0].clone(),
                replicas: Some(group.clone()),
            },
        })
        .unwrap();
    let mut replicas: Vec<_> = (0..3)
        .map(|i| {
            let mut config = data[1].clone();
            config.manager = Some(manager.connection.clone());
            config.nodes = 1;
            config.listen = endpoints[i].clone();
            config.persistence = None;
            config.engine = EngineConfig::RocksDb {
                history: Default::default(),
                directory: root.path().join(format!("replica-{i}/rows")),
                masstree: false,
            };
            config.replication = Some(ReplicaConfig {
                promotion: Default::default(),
                group: group.group,
                id: i as u16 + 1,
                address: None,
                listen: rafts[i].clone(),
                peers: rafts
                    .iter()
                    .enumerate()
                    .map(|(j, a)| ReplicaPeer {
                        id: j as u16 + 1,
                        address: a.clone(),
                        endpoint: endpoints[j].clone(),
                    })
                    .collect(),
                directory: root.path().join(format!("replica-{i}/log")),
                create: true,
                sync_writes: true,
            });
            node_process::Process::spawn(config)
        })
        .collect();
    let activate = Change {
        client: 92,
        sequence: 2,
        expected_version: 1,
        action: Action::Activate(1),
    };
    wait_registry(|| manager.connection.change(&activate).is_ok());
    let nonce = TxnId {
        client: 93,
        sequence: 1,
    };
    manager.call(
        control::ADMIN_BEGIN,
        &control::encode_begin(&control::Begin {
            nonce,
            table_name: b"default".to_vec(),
            lo: Vec::new(),
            hi: None,
            source: 0,
            destination: 1,
        })
        .unwrap(),
    );
    wait_registry(|| {
        control::decode_outcome(
            &manager.call(control::ADMIN_POLL, &control::encode_nonce(nonce).unwrap()),
        )
        .unwrap()
        .1 == 1
    });
    let network = Network::default();
    let leader = network
        .find_leader(1, &group, Duration::from_secs(2))
        .unwrap();
    let failed = endpoints.iter().position(|a| a == &leader).unwrap();
    manager.crash();
    replicas[failed].crash();
    let mut successor = String::new();
    wait_registry(|| {
        network
            .find_leader(1, &group, Duration::from_millis(200))
            .is_ok_and(|a| {
                if a == leader {
                    false
                } else {
                    successor = a;
                    true
                }
            })
    });
    let mut blocked = GatewayClient::connect(successor.clone(), Duration::from_secs(5)).unwrap();
    let unavailable = blocked
        .resolve(request.clone())
        .and_then(|route| blocked.get(route, b"key"));
    assert!(
        unavailable.is_err(),
        "new data leader must refresh membership before coordinating"
    );
    manager.restart();
    let mut recovered = GatewayClient::connect(successor, Duration::from_secs(5)).unwrap();
    wait_registry(|| {
        recovered
            .resolve(request.clone())
            .is_ok_and(|r| r.owner == 1)
    });
    let route = recovered.resolve(request).unwrap();
    assert_eq!(
        recovered.get(route, b"key").unwrap().as_deref(),
        Some(b"replicated addition".as_slice())
    );
    for (i, replica) in replicas.iter_mut().enumerate() {
        if i != failed {
            replica.stop();
        }
    }
    source.stop();
    manager.stop();
}

#[test]
fn never_activated_shard_can_be_cancelled_through_cli_without_reusing_its_identity() {
    use mako_runtime::manager::registry::{core, Action, Change, Receipt};
    let root = tempfile::tempdir().unwrap();
    let data = configs(root.path());
    let mut manager = manager_process::Manager::for_node(&data[0]);
    let request = Change {
        client: 1001,
        sequence: 1,
        expected_version: 0,
        action: Action::Add {
            id: 2,
            endpoint: "127.0.0.1:49999".into(),
            replicas: None,
        },
    };
    let path = root.path().join("add.json");
    std::fs::write(&path, serde_json::to_vec(&request).unwrap()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mako_admin"))
        .args([
            "membership",
            &manager.connection.endpoints[0],
            path.to_str().unwrap(),
            "--cluster",
            &manager.connection.cluster,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Receipt = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt.request, request);
    assert!(receipt.complete);
    let cancel = Change {
        client: 1001,
        sequence: 2,
        expected_version: 1,
        action: Action::Remove(2),
    };
    assert!(manager.connection.change(&cancel).unwrap().complete);
    assert_eq!(
        manager.connection.registry().unwrap().phase(2),
        core::REMOVED
    );
    assert!(manager
        .connection
        .change(&Change {
            client: 1001,
            sequence: 3,
            expected_version: 2,
            action: request.action
        })
        .is_err());
    manager.stop();
}

fn replica_cli(connection: &Connection, timeout: &str) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mako_admin"));
    command
        .env_remove("MAKO_ADMIN_CONFIG")
        .env_remove("MAKO_CONTEXT")
        .env("XDG_CONFIG_HOME", "/nonexistent-mako-admin-fixture")
        .args([
            "--cluster",
            &connection.cluster,
            "--endpoint",
            &connection.endpoints.join(","),
            "--format",
            "json",
            "--timeout-ms",
            timeout,
            "replica",
        ]);
    command
}

fn promote_cli(connection: &Connection, timeout: &str) -> std::process::Command {
    let mut command = replica_cli(connection, timeout);
    command.args(["promote", "0", "2", "--request-id", "901:2"]);
    command
}

// Restart assertions can fail while the CLI is still polling. Reap that
// command before the fixture releases the manager and replica addresses.
struct WaitingPromotion(Option<std::process::Child>);

impl WaitingPromotion {
    fn child(&mut self) -> &mut std::process::Child {
        self.0.as_mut().unwrap()
    }
    fn output(mut self) -> std::process::Output {
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Drop for WaitingPromotion {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn waiting_promote(connection: &Connection, timeout: &str) -> WaitingPromotion {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let child = promote_cli(connection, timeout)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cli = WaitingPromotion(Some(child));
    let mut stderr = BufReader::new(cli.child().stderr.take().unwrap());
    let progress = (&mut stderr)
        .lines()
        .map_while(Result::ok)
        .find(|s| s.contains("learner 2 is"))
        .expect("progress before completion");
    cli.child().stderr = Some(stderr.into_inner());
    assert!(progress.contains("bytes behind") && progress.contains("offline=true"));
    cli
}

#[cfg(unix)]
fn interrupt_promote(connection: &Connection) {
    let mut cli = waiting_promote(connection, "15000");
    // SAFETY: signal only our own waiting CLI after its receipt is durable.
    assert_eq!(
        unsafe { libc::kill(cli.child().id() as i32, libc::SIGINT) },
        0
    );
    let output = cli.output();
    assert_eq!(output.status.code(), Some(130), "{output:?}");
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["data"]["learner_status"]["offline"], true);
    assert_eq!(result["data"]["request"]["sequence"], 2);
}

#[test]
fn manager_replaces_live_replica_and_recovers_durable_intent() {
    use mako_runtime::{
        manager::registry::{Action, Change},
        node::{ReplicaConfig, ReplicaPeer},
        replication::ReplicaChange,
        wire::{HistoryLimit, HistoryOptions, HistoryWindow, Message, Reply},
    };
    let root = tempfile::tempdir().unwrap();
    let endpoints: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let rafts: Vec<_> = (0..3)
        .map(|_| {
            manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string()
        })
        .collect();
    let mut template = configs(root.path()).remove(0);
    template.nodes = 1;
    template.peers = BTreeMap::from([(0, endpoints[0].clone())]);
    template.listen = endpoints[0].clone();
    template.replica_groups = BTreeMap::from([(
        0,
        ReplicaSet {
            group: 800,
            endpoints: vec![endpoints[0].clone()],
        },
    )]);
    let mut manager = manager_process::Manager::for_node(&template);
    template.manager = Some(manager.connection.clone());
    template.persistence = None;
    let node_config = |i: usize| {
        let mut config = template.clone();
        config.listen = endpoints[i].clone();
        config.engine = EngineConfig::RocksDb {
            history: HistoryOptions {
                window: Some(HistoryWindow::Seconds(0)),
                ..Default::default()
            },
            directory: root.path().join(format!("replica-{i}/rows")),
            masstree: false,
        };
        config.replication = Some(ReplicaConfig {
            promotion: Default::default(),
            group: 800,
            id: i as u16 + 1,
            address: None,
            listen: rafts[i].clone(),
            peers: vec![ReplicaPeer {
                id: 1,
                address: rafts[0].clone(),
                endpoint: endpoints[0].clone(),
            }],
            directory: root.path().join(format!("replica-{i}/journal")),
            create: true,
            sync_writes: true,
        });
        config
    };
    let mut mapped = node_config(0);
    mapped.listen = mapped.listen.replace("127.0.0.1", "0.0.0.0");
    let mut first = node_process::Process::start(mapped);
    let registry = manager.connection.registry().unwrap();
    let assigned = registry.replicas()[&0].group;
    assert_ne!(assigned, 0);
    assert_ne!(assigned, 800);
    assert_eq!(
        registry.shards[&0].replicas.as_ref().unwrap().group,
        assigned
    );
    assert_eq!(manager.connection.replication(0).unwrap().group, assigned);
    let mut client = GatewayClient::connect(endpoints[0].clone(), Duration::from_secs(5)).unwrap();
    let query = RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: b"key".to_vec(),
    };
    let route = client.resolve(query.clone()).unwrap();
    client
        .put(route.clone(), b"key", b"before membership")
        .unwrap();
    let submit = |sequence, change| {
        let registry = manager.connection.registry().unwrap();
        let state = manager.connection.replication(0).unwrap();
        let request = Change {
            client: 901,
            sequence,
            expected_version: registry.version,
            action: Action::Replica {
                id: 0,
                expected_index: state.index,
                change,
            },
        };
        let receipt = manager.connection.change(&request).unwrap();
        assert!(!receipt.complete);
        request
    };
    let wait = |connection: &Connection, request: &Change| {
        wait_registry(|| connection.change(request).is_ok_and(|r| r.complete));
    };
    // Send an unnormalized request on the wire, bypassing the CLI and SDK.
    // A spelling alias of an occupied address must not leave pending work.
    let group_state = manager.connection.replication(0).unwrap();
    let alias = |addr: &str| addr.replace(':', ":0");
    for (change, reason) in [
        (ReplicaChange::Promote(2), "learner"),
        (ReplicaChange::Remove(1), "voter"),
        (
            ReplicaChange::AddLearner {
                id: 2,
                raft: alias(&endpoints[0]),
                endpoint: endpoints[1].clone(),
            },
            "address",
        ),
        (
            ReplicaChange::AddLearner {
                id: 2,
                raft: "[::1]:9".into(),
                endpoint: endpoints[1].clone(),
            },
            "IPv4",
        ),
    ] {
        let invalid = Change {
            client: 901,
            sequence: 1,
            expected_version: registry.version,
            action: Action::Replica {
                id: 0,
                expected_index: group_state.index,
                change,
            },
        };
        let error = manager
            .connection
            .call(
                &Network::default(),
                mako_runtime::manager::registry::CHANGE,
                &mako_runtime::wire::encode(&invalid).unwrap(),
            )
            .unwrap_err();
        assert_eq!(error.code, mako_runtime::wire::ErrorCode::Invalid);
        assert!(error.message.contains(reason), "{error:?}");
        assert_eq!(manager.connection.registry().unwrap(), registry);
    }
    let add = submit(
        1,
        ReplicaChange::AddLearner {
            id: 2,
            raft: rafts[1].clone(),
            endpoint: endpoints[1].clone(),
        },
    );
    wait(&manager.connection, &add);
    // The raw RPC path normalizes before checking the saved request ID.
    let mut retry = add.clone();
    if let Action::Replica {
        change: ReplicaChange::AddLearner { raft, endpoint, .. },
        ..
    } = &mut retry.action
    {
        *raft = alias(raft);
        *endpoint = alias(endpoint);
    }
    let bytes = manager
        .connection
        .call(
            &Network::default(),
            mako_runtime::manager::registry::CHANGE,
            &mako_runtime::wire::encode(&retry).unwrap(),
        )
        .unwrap();
    let receipt: mako_runtime::manager::registry::Receipt =
        mako_runtime::wire::decode(&bytes).unwrap();
    assert_eq!(receipt.request, add);
    let mut wrong = node_config(1);
    wrong.replication.as_mut().unwrap().id = 1;
    assert!(mako_runtime::manager::configure(&mut wrong).is_err());
    let mut wrong = node_config(1);
    wrong.replication.as_mut().unwrap().listen = rafts[0].clone();
    assert!(mako_runtime::manager::configure(&mut wrong).is_err());
    let mut wrong = node_config(1);
    wrong.replication.as_mut().unwrap().peers.push(ReplicaPeer {
        id: 2,
        address: rafts[1].clone(),
        endpoint: endpoints[1].clone(),
    });
    assert!(mako_runtime::manager::configure(&mut wrong).is_err());
    let mut learner = node_config(1);
    mako_runtime::manager::configure(&mut learner).unwrap();
    assert_eq!(learner.replication.unwrap().group, assigned);
    // Offline learners never raise quorum. A promotion intent survives manager
    // checkpoint/restart and cannot complete until the learner catches up.
    client
        .put(route.clone(), b"key", b"while learner offline")
        .unwrap();
    // The two learner reports below must describe the exact same log
    // prefix. Let cleanup order its entry for the offline write first.
    let network = Network::default();
    wait_registry(|| {
        let reply = network
            .call(
                &endpoints[0],
                Message::History {
                    owner: 0,
                    change: None,
                },
                Duration::from_secs(5),
            )
            .unwrap();
        let Reply::History { owner: 0, status } = reply else {
            panic!("history: {reply:?}");
        };
        let status = status.unwrap();
        assert_eq!(status.window, HistoryWindow::Seconds(0));
        !status.cutoff.is_zero() && status.held_by == HistoryLimit::CaughtUp
    });
    let abandoned = submit(8, ReplicaChange::Promote(2));
    let withdraw = |connection: &Connection, target: &str, request: &str| {
        replica_cli(connection, "15000")
            .args(["withdraw", "0", target, "--request-id", request])
            .output()
            .unwrap()
    };
    let output = withdraw(&manager.connection, "901:8", "901:9");
    assert!(output.status.success(), "{output:?}");
    assert!(withdraw(&manager.connection, "901:8", "901:9")
        .status
        .success());
    let old = manager.connection.change(&abandoned).unwrap();
    assert_eq!(
        serde_json::to_value(&old).unwrap()["promotion"],
        "Withdrawn"
    );
    assert!(!old.pending() && !old.complete);
    let output = replica_cli(&manager.connection, "15000")
        .args(["promote", "0", "2", "--request-id", "901:8"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["error"]["code"], "withdrawn");
    // The old ID is terminal, and another operation on this shard is allowed.
    let promote = submit(2, ReplicaChange::Promote(2));
    assert!(!manager.connection.change(&promote).unwrap().complete);
    let report = manager.connection.replication(0).unwrap();
    assert_eq!(report.promotion, Default::default());
    let gap = report.learner_status[0];
    assert!(gap.offline && !gap.ready && gap.entries_behind > 0 && gap.bytes_behind > 0);
    #[cfg(unix)]
    {
        let mut updated = node_config(0);
        updated.listen = updated.listen.replace("127.0.0.1", "0.0.0.0");
        let limits = mako_runtime::replication::PromotionLimits {
            max_entries: 17,
            max_bytes: 8096,
        };
        updated.replication.as_mut().unwrap().promotion = limits;
        first.reload_promotion(&updated);
        wait_registry(|| {
            manager
                .connection
                .replication(0)
                .is_ok_and(|s| s.promotion == limits)
        });
        interrupt_promote(&manager.connection);
    }
    let output = promote_cli(&manager.connection, "1500").output().unwrap();
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["error"]["code"], "pending");
    let pending = &result["data"];
    assert_eq!(pending["request"], serde_json::to_value(&promote).unwrap());
    assert_eq!(
        pending["learner_status"],
        serde_json::to_value(gap).unwrap()
    );
    let forbidden = Change {
        client: 901,
        sequence: 3,
        expected_version: manager.connection.registry().unwrap().version,
        action: Action::Drain(0),
    };
    assert!(manager.connection.change(&forbidden).is_err());
    let mut cli = waiting_promote(&manager.connection, "30000");
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    assert!(!manager.connection.change(&promote).unwrap().complete);
    let restored = manager.connection.registry().unwrap();
    assert_eq!(restored.replicas()[&0].group, assigned);
    assert_eq!(restored.shards[&0].founder_label, Some(800));
    assert_eq!(
        restored.shards[&0].replicas.as_ref().unwrap().group,
        assigned
    );
    // Keep the same CLI wait alive through both a manager restart and
    // a new leader term. No learner has answered in either term yet.
    first.crash();
    let mut reopen = node_config(0);
    reopen.replication.as_mut().unwrap().create = false;
    first = node_process::Process::start(reopen);
    wait_registry(|| {
        manager.connection.replication(0).is_ok_and(|report| {
            report
                .learner_status
                .first()
                .is_some_and(|next| next.offline && !next.ready && next.last > gap.last)
        })
    });
    assert!(
        cli.child().try_wait().unwrap().is_none(),
        "promotion stopped before the learner started: {:?}",
        cli.output()
    );
    let mut second = node_process::Process::spawn(node_config(1));
    wait(&manager.connection, &promote);
    let output = cli.output();
    assert!(output.status.success(), "{output:?}");
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["data"]["complete"], true);
    assert_eq!(result["data"]["promotion"], "Confirmed");
    assert_eq!(result["data"]["quorum"]["voters"], 2);
    assert_eq!(result["data"]["quorum"]["confirmed"], 2);
    let elected = manager.connection.replication(0).unwrap();
    let through = elected.membership_confirmation_index;
    assert!(through >= elected.index && elected.index > 0);
    assert_eq!(result["data"]["quorum"]["through"], through);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(&format!("through log index {through}"))
    );
    assert_eq!(
        result["data"]["request"],
        serde_json::to_value(&promote).unwrap()
    );
    assert_eq!(elected.voters.len(), 2);
    assert_eq!(elected.group, assigned);
    for (voter, endpoint) in elected.voters.iter().zip(&endpoints) {
        assert_eq!(&voter.endpoint, endpoint);
    }
    // A checkpoint must retain both terminal outcomes and their original
    // request IDs, the confirmation cut and the founder's allocated group.
    let confirmed = manager.connection.change(&promote).unwrap();
    assert_eq!(confirmed.quorum.unwrap().through, through);
    let saved = manager.connection.registry().unwrap();
    assert!(saved.receipts.values().all(|receipt| !receipt.pending()));
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    assert_eq!(manager.connection.registry().unwrap(), saved);
    assert_eq!(manager.connection.change(&promote).unwrap(), confirmed);
    assert_eq!(manager.connection.change(&abandoned).unwrap(), old);
    assert_eq!(
        withdraw(&manager.connection, "901:2", "901:10")
            .status
            .code(),
        Some(4)
    );
    assert_eq!(manager.connection.change(&abandoned).unwrap(), old);
    // A retained nonce with changed contents is always rejected.
    let mut conflict = promote.clone();
    conflict.action = Action::Drain(0);
    assert!(manager.connection.change(&conflict).is_err());
    let registry = manager.connection.registry().unwrap();
    let state = manager.connection.replication(0).unwrap();
    let remove = Change {
        client: 901,
        sequence: 4,
        expected_version: registry.version,
        action: Action::Replica {
            id: 0,
            expected_index: state.index,
            change: ReplicaChange::Remove(1),
        },
    };
    manager.connection.change(&remove).unwrap();
    wait(&manager.connection, &remove);
    first.crash();
    wait_registry(|| {
        manager
            .connection
            .replication(0)
            .is_ok_and(|r| r.group == assigned)
    });
    let mut replacement =
        GatewayClient::connect(endpoints[1].clone(), Duration::from_secs(5)).unwrap();
    wait_registry(|| replacement.resolve(query.clone()).is_ok());
    let route = replacement.resolve(query.clone()).unwrap();
    // Routing can be ready before the survivor finishes its leader transition.
    // Only definite aborts may retry; a wrong value or uncertain result fails.
    wait_registry(|| match replacement.get(route.clone(), b"key") {
        Ok(value) => {
            assert_eq!(value.as_deref(), Some(b"while learner offline".as_slice()));
            true
        }
        Err(error)
            if matches!(
                error.code,
                mako_runtime::wire::ErrorCode::Conflict | mako_runtime::wire::ErrorCode::Busy
            ) =>
        {
            false
        }
        Err(error) => panic!("replacement read: {error:?}"),
    });
    replacement.put(route, b"key", b"new leader").unwrap();
    // Compact then recover with the original seeds, which name only the removed
    // replica. Durable membership, not the startup list, elects the survivor.
    match Network::default()
        .call(
            &endpoints[1],
            mako_runtime::wire::Message::Checkpoint { owner: 0 },
            Duration::from_secs(10),
        )
        .unwrap()
    {
        mako_runtime::wire::Reply::Checkpoint { position, .. } => {
            position.unwrap();
        }
        reply => panic!("checkpoint: {reply:?}"),
    }
    second.crash();
    let mut reopen = node_config(1);
    reopen.replication.as_mut().unwrap().create = false;
    let mut second = node_process::Process::start(reopen);
    let mut replacement =
        GatewayClient::connect(endpoints[1].clone(), Duration::from_secs(5)).unwrap();
    let route = replacement.resolve(query.clone()).unwrap();
    assert_eq!(
        replacement.get(route, b"key").unwrap().as_deref(),
        Some(b"new leader".as_slice())
    );
    let state = manager.connection.replication(0).unwrap();
    assert_eq!(
        state.voters.iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![2]
    );
    assert_eq!(state.removed, vec![1]);
    let final_remove = Change {
        client: 901,
        sequence: 5,
        expected_version: manager.connection.registry().unwrap().version,
        action: Action::Replica {
            id: 0,
            expected_index: state.index,
            change: ReplicaChange::Remove(2),
        },
    };
    assert!(manager.connection.change(&final_remove).is_err());
    // Only the server ID is retired. Both former addresses can be used by
    // another learner, even if the removed voter was the default endpoint.
    let directory = manager.connection.registry().unwrap();
    assert_eq!(directory.shards[&0].endpoint, endpoints[1]);
    assert_eq!(directory.replicas()[&0].endpoints, [endpoints[1].clone()]);
    let readd = Change {
        client: 901,
        sequence: 6,
        expected_version: directory.version,
        action: Action::Replica {
            id: 0,
            expected_index: state.index,
            change: ReplicaChange::AddLearner {
                id: 3,
                raft: rafts[0].clone(),
                endpoint: endpoints[0].clone(),
            },
        },
    };
    manager.connection.change(&readd).unwrap();
    wait(&manager.connection, &readd);
    let mut fresh = node_config(0);
    fresh.engine = EngineConfig::RocksDb {
        history: Default::default(),
        directory: root.path().join("new/rows"),
        masstree: false,
    };
    let replica = fresh.replication.as_mut().unwrap();
    replica.id = 3;
    replica.group = assigned;
    replica.address = Some(rafts[0].clone());
    replica.listen = rafts[0].replace("127.0.0.1", "0.0.0.0");
    replica.directory = root.path().join("new/journal");
    replica.peers = vec![ReplicaPeer {
        id: 2,
        address: rafts[1].clone(),
        endpoint: endpoints[1].clone(),
    }];
    let mut third = node_process::Process::spawn(fresh);
    wait_registry(|| {
        manager
            .connection
            .replication(0)
            .is_ok_and(|r| r.learner_status.iter().any(|p| p.id == 3 && p.ready))
    });
    // A managed server announces readiness only after taking authority.
    let change = |sequence, change| {
        let request = Change {
            client: 902,
            sequence,
            expected_version: manager.connection.registry().unwrap().version,
            action: Action::Replica {
                id: 0,
                expected_index: manager.connection.replication(0).unwrap().index,
                change,
            },
        };
        manager.connection.change(&request).unwrap();
        wait(&manager.connection, &request);
    };
    change(7, ReplicaChange::Promote(3));
    change(8, ReplicaChange::Remove(2));
    third.wait_ready();
    let mut current = GatewayClient::connect(endpoints[0].clone(), Duration::from_secs(5)).unwrap();
    let route = current.resolve(query).unwrap();
    assert_eq!(
        current.get(route, b"key").unwrap().as_deref(),
        Some(b"new leader".as_slice())
    );
    second.stop();
    // The original reservation for 2 remains replayable, but cannot veto 4.
    change(
        9,
        ReplicaChange::AddLearner {
            id: 4,
            raft: rafts[1].clone(),
            endpoint: endpoints[1].clone(),
        },
    );
    assert_eq!(manager.connection.change(&add).unwrap().request, add);
    let mut next = node_config(1);
    let replica = next.replication.as_mut().unwrap();
    replica.id = 4;
    replica.peers[0].id = 3;
    mako_runtime::manager::configure(&mut next).unwrap();
    third.stop();
    manager.stop();
}

#[test]
fn prepared_transaction_resolves_after_all_saved_coordinator_endpoints_are_removed() {
    use mako_runtime::{
        manager::registry::{Action as RegistryAction, Change},
        node::{ReplicaConfig, ReplicaPeer, RunningNode},
        replication::ReplicaChange,
        wire::*,
    };
    use sto_core::protocol::journal::{self, Member, Outcome, Record, Transaction, TransactionId};
    let root = tempfile::tempdir().unwrap();
    let mut configs = configs(root.path());
    for config in &mut configs {
        config.tables[0].initial_owner = 1;
    }
    let old = configs[0].listen.clone();
    let replacement = manager_process::listener()
        .local_addr()
        .unwrap()
        .to_string();
    let raft0 = manager_process::listener()
        .local_addr()
        .unwrap()
        .to_string();
    let raft1 = manager_process::listener()
        .local_addr()
        .unwrap()
        .to_string();
    for config in &mut configs {
        config.replica_groups = BTreeMap::from([(
            0,
            ReplicaSet {
                group: 801,
                endpoints: vec![old.clone()],
            },
        )]);
    }
    let mut manager = manager_process::Manager::for_node(&configs[0]);
    for config in &mut configs {
        config.manager = Some(manager.connection.clone());
    }
    configs[0].persistence = None;
    configs[0].replication = Some(ReplicaConfig {
        promotion: Default::default(),
        group: 801,
        id: 1,
        address: None,
        listen: raft0.clone(),
        peers: vec![ReplicaPeer {
            id: 1,
            address: raft0,
            endpoint: old.clone(),
        }],
        directory: root.path().join("coordinator-log"),
        create: true,
        sync_writes: true,
    });
    let mut coordinator = RunningNode::start(configs[0].clone()).unwrap();
    let mut participant = node_process::Process::start(configs[1].clone());
    wait_registry(|| coordinator.ready());
    let mut new_config = configs[0].clone();
    new_config.listen = replacement.clone();
    new_config.engine = EngineConfig::RocksDb {
        history: Default::default(),
        directory: root.path().join("replacement-rows"),
        masstree: false,
    };
    let replica = new_config.replication.as_mut().unwrap();
    replica.id = 2;
    replica.listen = raft1.clone();
    replica.directory = root.path().join("replacement-log");
    let change = |sequence, desired| {
        let request = Change {
            client: 902,
            sequence,
            expected_version: manager.connection.registry().unwrap().version,
            action: RegistryAction::Replica {
                id: 0,
                expected_index: manager.connection.replication(0).unwrap().index,
                change: desired,
            },
        };
        manager.connection.change(&request).unwrap();
        wait_registry(|| {
            manager
                .connection
                .change(&request)
                .is_ok_and(|r| r.complete)
        });
    };
    change(
        1,
        ReplicaChange::AddLearner {
            id: 2,
            raft: raft1,
            endpoint: replacement.clone(),
        },
    );
    let mut replacement_process = node_process::Process::spawn(new_config);
    change(2, ReplicaChange::Promote(2));
    let network = Network::default();
    let gateway =
        GatewayClient::connect(participant.address.clone(), Duration::from_secs(5)).unwrap();
    let query = RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: b"prepared".to_vec(),
    };
    let route = gateway.resolve(query.clone()).unwrap();
    let send = |message| {
        network
            .call(&participant.address, message, Duration::from_secs(5))
            .unwrap()
    };
    let Reply::OpenStream(Ok(lease)) = send(Message::OpenStream {
        stream: Stream { node: 0, worker: 0 },
        nonce: 42,
    }) else {
        panic!("stream");
    };
    let id = TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: 42,
        attempt: 1,
        token: [0; 2],
    };
    let stage = send(Message::Participant(Request {
        stream: Stream { node: 0, worker: 0 },
        identity: Identity {
            incarnation: lease,
            attempt: 1,
            sequence: 1,
            term: 0,
        },
        action: Action::Stage {
            writes: vec![Write {
                access: route.access,
                mutation: Mutation::Put,
                key: b"prepared".to_vec(),
                value: b"saved commit".to_vec(),
            }],
        },
    }));
    assert!(
        matches!(stage, Reply::Participant(Response { result: Ok(_), .. })),
        "stage: {stage:?}"
    );
    let control = |action| {
        send(Message::Transaction(TransactionRequest {
            id,
            lease,
            term: 0,
            action,
        }))
    };
    let Reply::Transaction(TransactionResponse {
        result:
            Ok(TransactionValue::Locked {
                timestamp,
                durable: true,
            }),
        ..
    }) = control(TransactionAction::Lock)
    else {
        panic!("lock");
    };
    let transaction = Transaction {
        version: journal::VERSION,
        id,
        commit_time: CommitTime::new(timestamp, DistributedTerm::new(0).unwrap()),
        durable: true,
        members: vec![
            Member {
                owner: 0,
                endpoints: vec![old.clone()],
                lease: 1,
            },
            Member {
                owner: 1,
                endpoints: vec![participant.address.clone()],
                lease,
            },
        ],
    };
    coordinator
        .store
        .journal
        .apply(&Record::Begin(transaction.clone()))
        .unwrap();
    assert!(matches!(
        control(TransactionAction::Prepare(transaction.clone())),
        Reply::Transaction(TransactionResponse {
            result: Ok(TransactionValue::Prepared),
            ..
        })
    ));
    // Save the decision while the participant is down. It must recover its
    // prepared write and find this decision through entirely new endpoints.
    participant.crash();
    coordinator
        .store
        .journal
        .apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
    coordinator.store.log.checkpoint().unwrap();
    change(3, ReplicaChange::Remove(1));
    coordinator.shutdown();
    drop(coordinator);
    assert!(network
        .call(&old, Message::ReplicaStatus, Duration::from_millis(200))
        .is_err());
    configs[1].persistence.as_mut().unwrap().create = false;
    let mut participant = node_process::Process::start(configs[1].clone());
    let finish = Message::Transaction(TransactionRequest {
        id,
        lease,
        term: 0,
        action: TransactionAction::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Commit,
        },
    });
    wait_registry(|| {
        matches!(
            network.call(&participant.address, finish.clone(), Duration::from_secs(2)),
            Ok(Reply::Transaction(TransactionResponse {
                result: Ok(TransactionValue::Completed(Outcome::Commit)),
                ..
            }))
        )
    });
    assert_eq!(
        transaction.members[0].endpoints,
        vec![old],
        "descriptor remains immutable"
    );
    let mut gateway =
        GatewayClient::connect(participant.address.clone(), Duration::from_secs(5)).unwrap();
    let route = gateway.resolve(query).unwrap();
    assert_eq!(
        gateway.get(route, b"prepared").unwrap().as_deref(),
        Some(b"saved commit".as_slice())
    );
    participant.stop();
    replacement_process.stop();
    manager.stop();
}
