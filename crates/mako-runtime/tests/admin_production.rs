#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]
use mako_runtime::{
    manager::{
        self, inspection,
        registry::{Action, Change},
    },
    migration::{Kind, TableSpec},
    rpc::{Network, RpcServer},
    wire::{self, Message, Reply},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[path = "support/manager_process.rs"]
mod manager_process;
fn manifest() -> manager::Manifest {
    manager::Manifest {
        workers: 1,
        nodes: 2,
        tables: vec![TableSpec {
            access: Default::default(),
            id: 1,
            name: "default".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        warehouses_per_shard: 0,
        peers: (0..2)
            .map(|i| {
                (
                    i,
                    manager_process::listener()
                        .local_addr()
                        .unwrap()
                        .to_string(),
                )
            })
            .collect(),
        replica_groups: BTreeMap::new(),
        durable_shards: true,
    }
}
fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mako_admin"));
    for name in [
        "MAKO_ENDPOINTS",
        "MAKO_CLUSTER",
        "MAKO_TIMEOUT_MS",
        "MAKO_ADMIN_CONFIG",
        "MAKO_CONTEXT",
    ] {
        command.env_remove(name);
    }
    command.env("XDG_CONFIG_HOME", "/nonexistent-mako-production-fixture");
    command
}
fn connected(connection: &manager::Connection) -> Command {
    let mut command = cli();
    command.args([
        "--cluster",
        &connection.cluster,
        "--endpoint",
        &connection.endpoints.join(","),
        "--format",
        "json",
        "--timeout-ms",
        "10000",
    ]);
    command
}
fn result(connection: &manager::Connection, args: &[&str]) -> Value {
    let output = connected(connection).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    value["data"].clone()
}
fn metrics(connection: &manager::Connection, network: &Network) -> inspection::Metrics {
    match network
        .call(
            &connection.endpoints[0],
            Message::Manager {
                cluster: connection.cluster.clone(),
                operation: inspection::METRICS,
                payload: Vec::new(),
            },
            Duration::from_secs(1),
        )
        .unwrap()
    {
        Reply::Migration { status: 0, payload } => wire::decode(&payload).unwrap(),
        reply => panic!("unexpected {reply:?}"),
    }
}
#[test]
fn saved_requests_and_scripts_survive_output_path_collisions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("request.json");
    let contents = serde_json::to_vec(&Change {
        client: 901,
        sequence: 1,
        expected_version: 0,
        action: Action::Drain(1),
    })
    .unwrap();
    std::fs::write(&path, &contents).unwrap();
    let output = cli()
        .args([
            "--output",
            path.to_str().unwrap(),
            "request",
            "apply",
            path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read(&path).unwrap(), contents);
    let script = root.path().join("operations.txt");
    std::fs::write(&script, "cluster capabilities\n").unwrap();
    let output = cli()
        .args([
            "--output",
            script.to_str().unwrap(),
            "-f",
            script.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "cluster capabilities\n"
    );
}
#[test]
fn script_context_does_not_inherit_another_deployments_endpoint() {
    let root = tempfile::tempdir().unwrap();
    struct Children(Vec<std::process::Child>);
    impl Drop for Children {
        fn drop(&mut self) {
            for child in &mut self.0 {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let configs: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|cluster| manager::Config {
            cluster: cluster.into(),
            listen: manager_process::listener()
                .local_addr()
                .unwrap()
                .to_string(),
            directory: root.path().join(cluster),
            create: true,
            manifest: manifest(),
            replication: None,
        })
        .collect();
    let _children = Children(
        configs
            .iter()
            .map(|config| manager_process::spawn(config, &[]))
            .collect(),
    );
    let profile = root.path().join("profiles.json");
    std::fs::write(&profile,serde_json::to_vec(&json!({"current":"first","contexts":{"first":{"cluster":"first","endpoints":[configs[0].listen]},"second":{"cluster":"second","endpoints":[configs[1].listen]}}})).unwrap()).unwrap();
    let output = cli()
        .args([
            "--config",
            profile.to_str().unwrap(),
            "--cluster",
            "first",
            "--endpoint",
            &configs[0].listen,
            "--format",
            "json",
            "-c",
            "--context second status",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"]["cluster"], "second");
    assert_eq!(value["data"]["endpoints"][0]["endpoint"], configs[1].listen);
}
#[test]
fn metrics_remain_available_under_overload_and_shutdown_rejects_queued_mutations() {
    let mut manager = manager_process::Manager::start(manifest());
    let network = Arc::new(Network::default());
    let pending = Arc::new(Mutex::new(Vec::new()));
    let retained = pending.clone();
    let (received, receive) = std::sync::mpsc::sync_channel(1);
    let blackhole = RpcServer::start(&network, "127.0.0.1:0", move |_, reply| {
        retained.lock().unwrap().push(reply);
        let _ = received.try_send(());
    })
    .unwrap();
    let add = Change {
        client: 902,
        sequence: 1,
        expected_version: 0,
        action: Action::Add {
            id: 2,
            endpoint: blackhole.address().into(),
            replicas: None,
        },
    };
    manager.connection.change(&add).unwrap();
    let activate = Message::Manager {
        cluster: manager.connection.cluster.clone(),
        operation: manager::registry::CHANGE,
        payload: wire::encode(&Change {
            client: 902,
            sequence: 2,
            expected_version: 1,
            action: Action::Activate(2),
        })
        .unwrap(),
    };
    let endpoint = manager.connection.endpoints[0].clone();
    let caller = network.clone();
    let blocked =
        std::thread::spawn(move || caller.call(&endpoint, activate, Duration::from_secs(10)));
    receive.recv_timeout(Duration::from_secs(5)).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(81));
    let mut callers = Vec::new();
    for _ in 0..80 {
        let network = network.clone();
        let barrier = barrier.clone();
        let endpoint = manager.connection.endpoints[0].clone();
        let request = Message::Manager {
            cluster: manager.connection.cluster.clone(),
            operation: manager::registry::CHANGE,
            payload: wire::encode(&Change {
                client: 902,
                sequence: 3,
                expected_version: 1,
                action: Action::Drain(1),
            })
            .unwrap(),
        };
        callers.push(std::thread::spawn(move || {
            barrier.wait();
            network.call(&endpoint, request, Duration::from_secs(10))
        }));
    }
    barrier.wait();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snapshot = metrics(&manager.connection, &network);
        if std::env::var_os("MAKO_REQUIRE_PRODUCTION").is_some() {
            assert!(
                !snapshot.test_hooks,
                "release qualification enabled test hooks"
            );
        }
        if snapshot.queued == snapshot.queue_capacity && snapshot.rejected > 0 {
            assert_eq!(snapshot.active, 1);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queue overload was not exercised: {snapshot:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    manager.terminate();
    let _ = blocked.join().unwrap();
    for caller in callers {
        let _ = caller.join().unwrap();
    }
    drop(blackhole);
    pending.lock().unwrap().clear();
    manager.restart();
    let registry = manager.connection.registry().unwrap();
    assert_eq!(registry.phase(1), manager::registry::core::ACTIVE);
    assert!(
        !registry.receipts.contains_key(&(902, 3)),
        "queued mutation ran after shutdown admission closed"
    );
    assert!(
        !registry.receipts.contains_key(&(902, 2)),
        "unready shard unexpectedly activated"
    );
    assert_eq!(registry.receipts[&(902, 1)].request, add);
    manager.stop();
}
#[test]
fn interrupt_stops_watch_and_sigterm_preserves_manager_state() {
    let mut manager = manager_process::Manager::start(manifest());
    let mut child = connected(&manager.connection)
        .args(["--format", "jsonl", "--watch-ms", "50", "status"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["ok"], true);
    // SAFETY: the test owns this live child.
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(130));
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("watch ignored interrupt");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    manager.terminate();
    manager.restart();
    result(&manager.connection, &["health"]);
    manager.stop();
}
fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
#[test]
fn repeated_admin_replay_checkpoint_restart_and_cold_restore_keep_exact_receipts() {
    let root = tempfile::tempdir().unwrap();
    let mut manager = manager_process::Manager::start(manifest());
    let mut saved = Vec::new();
    for n in 0..20u32 {
        let id = n + 2;
        let endpoint = manager_process::listener()
            .local_addr()
            .unwrap()
            .to_string();
        let request_id = format!("903:{}", n * 2 + 1);
        let path = root.path().join(format!("request-{id}.json"));
        let receipt = result(
            &manager.connection,
            &[
                "shard",
                "add",
                &id.to_string(),
                &endpoint,
                "--request-id",
                &request_id,
                "--request-out",
                path.to_str().unwrap(),
            ],
        );
        assert_eq!(receipt["complete"], true);
        assert_eq!(
            result(
                &manager.connection,
                &["request", "apply", path.to_str().unwrap()]
            ),
            receipt
        );
        saved.push((request_id, receipt));
        result(
            &manager.connection,
            &[
                "shard",
                "remove",
                &id.to_string(),
                "--request-id",
                &format!("903:{}", n * 2 + 2),
                "--wait",
            ],
        );
        if n % 4 == 3 {
            result(&manager.connection, &["checkpoint", "manager"]);
            manager.crash();
            manager.restart();
        }
    }
    let status = result(&manager.connection, &["shard", "list"]);
    assert_eq!(status["retained_receipts"], 40);
    assert!(
        status["encoded_bytes"].as_u64().unwrap() < status["wire_limit_bytes"].as_u64().unwrap()
    );
    manager.terminate();
    let restored = root.path().join("restored-manager");
    copy_tree(&manager.config.directory, &restored);
    manager.config.directory = restored;
    manager.restart();
    for (id, receipt) in saved {
        assert_eq!(
            result(&manager.connection, &["request", "show", &id]),
            receipt
        );
    }
    result(&manager.connection, &["health"]);
    manager.stop();
}
