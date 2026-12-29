#![cfg(all(feature = "logging", feature = "rocksdb-engine"))]
use mako_runtime::{
    manager::{self, Manifest},
    migration::{Kind, TableSpec},
    node::{Config, EngineConfig, PersistenceConfig},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
#[path = "support/manager_process.rs"]
mod manager_process;
#[path = "support/node_process.rs"]
mod node_process;
fn configs(root: &std::path::Path) -> Vec<Config> {
    let peers: BTreeMap<_, _> = (0..2)
        .map(|i| {
            (
                i,
                manager_process::listener()
                    .local_addr()
                    .unwrap()
                    .to_string(),
            )
        })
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
                directory: root.join(format!("rows-{owner}")),
                masstree: false,
            },
            workers: 1,
            gateway_workers: 1,
            queue_capacity: 16,
            warehouses_per_shard: 0,
            peers: peers.clone(),
            migration: true,
            initial: vec![],
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: root.join(format!("log-{owner}")),
                create: true,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::new(),
        })
        .collect()
}
fn command(connection: &manager::Connection) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mako_admin"));
    for name in [
        "MAKO_ENDPOINTS",
        "MAKO_CLUSTER",
        "MAKO_TIMEOUT_MS",
        "MAKO_ADMIN_CONFIG",
        "MAKO_CONTEXT",
    ] {
        c.env_remove(name);
    }
    c.env("XDG_CONFIG_HOME", "/nonexistent-mako-admin-fixture");
    c.args([
        "--cluster",
        &connection.cluster,
        "--endpoint",
        &connection.endpoints.join(","),
        "--format",
        "json",
        "--timeout-ms",
        "15000",
    ]);
    c
}
fn run(connection: &manager::Connection, args: &[&str]) -> Output {
    command(connection).args(args).output().unwrap()
}
fn good(output: Output) -> Value {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let v: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(v["ok"], true);
    v["data"].clone()
}
#[test]
fn daemon_cli_inspection_saved_requests_conflicts_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let nodes = configs(root.path());
    let mut manager = manager_process::Manager::for_node(&nodes[0]);
    let c = &manager.connection;
    let status = good(run(c, &["status"]));
    assert_eq!(status["endpoints"][0]["mode"], "local");
    assert_eq!(status["endpoints"][0]["ready"], true);
    good(run(c, &["health"]));
    assert_eq!(run(c, &["health", "--shards"]).status.code(), Some(6));
    assert_eq!(good(run(c, &["table", "show", "default"]))["id"], 1);
    assert_eq!(
        good(run(c, &["route", "get", "default", "61"]))["routes"][0]["owner"],
        0
    );
    assert_eq!(
        good(run(c, &["migration", "list"]))["migrations"],
        json!([])
    );
    good(run(c, &["diagnostics"]));
    let path = root.path().join("request.json");
    let path = path.to_str().unwrap();
    let dry = good(run(
        c,
        &[
            "shard",
            "add",
            "2",
            "127.0.0.1:49999",
            "--request-id",
            "770:1",
            "--dry-run",
            "--request-out",
            path,
        ],
    ));
    assert_eq!(dry["request"]["Registry"]["expected_version"], 0);
    assert_eq!(good(run(c, &["shard", "list"]))["version"], 0);
    let first = good(run(c, &["request", "apply", path, "--wait"]));
    assert_eq!(first["complete"], true);
    assert_eq!(good(run(c, &["request", "apply", path])), first);
    let reused = run(
        c,
        &[
            "shard",
            "add",
            "2",
            "127.0.0.1:49998",
            "--request-id",
            "770:1",
        ],
    );
    assert_eq!(reused.status.code(), Some(4));
    let stale = run(
        c,
        &[
            "shard",
            "remove",
            "2",
            "--request-id",
            "770:2",
            "--expected-version",
            "0",
        ],
    );
    assert_eq!(stale.status.code(), Some(4));
    assert_eq!(good(run(c, &["request", "show", "770:1"])), first);
    assert_eq!(good(run(c, &["request", "wait", "770:1"])), first);
    good(run(
        c,
        &["shard", "remove", "2", "--request-id", "770:2", "--wait"],
    ));
    good(run(c, &["checkpoint", "manager"]));
    let legacy = Command::new(env!("CARGO_BIN_EXE_mako_admin"))
        .args(["registry", &c.endpoints[0], "--cluster", &c.cluster])
        .output()
        .unwrap();
    assert!(legacy.status.success());
    assert!(
        serde_json::from_slice::<Value>(&legacy.stdout).unwrap()["version"]
            .as_u64()
            .unwrap()
            >= 2
    );
    // Replicas without a group ID get a random one, which a retry finds again.
    let add = |request: &str, extra: &[&str]| {
        let words = ["shard", "add", "3", "127.0.0.1:49997", "--replica", "127.0.0.1:49997",
            "--replica", "127.0.0.1:49996", "--replica", "127.0.0.1:49995", "--request-id", request];
        good(run(c, &[&words, extra].concat()))
    };
    let assigned = |v: &Value| v["action"]["Add"]["replicas"]["group"].as_u64().unwrap();
    let dry = |request| assigned(&add(request, &["--dry-run"])["request"]["Registry"]);
    let ids = [dry("770:3"), dry("770:3"), dry("770:4")];
    assert!(ids.iter().all(|id| *id != 0) && ids[0] != ids[1] && ids[1] != ids[2], "{ids:?}");
    let added = add("770:3", &["--wait"]);
    assert_ne!(assigned(&added["request"]), 0);
    assert_eq!(add("770:3", &[]), added);
    let wrong = manager::Connection {
        cluster: "wrong-cluster".into(),
        endpoints: c.endpoints.clone(),
    };
    assert_eq!(run(&wrong, &["shard", "list"]).status.code(), Some(4));
    let name = manager::Connection {
        cluster: c.cluster.clone(),
        endpoints: vec![c.endpoints[0].replacen("127.0.0.1", "localhost", 1)],
    };
    good(run(&name, &["status"]));
    manager.crash();
    manager.restart();
    assert_eq!(
        good(run(&manager.connection, &["request", "show", "770:1"])),
        first
    );
    manager.stop();
}
#[test]
fn daemon_cli_scripts_watch_profiles_and_offline_validation() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let nodes = configs(root.path());
    let mut manager = manager_process::Manager::for_node(&nodes[0]);
    let c = &manager.connection;
    let watch = command(c)
        .args([
            "--format",
            "jsonl",
            "--watch-ms",
            "50",
            "--count",
            "2",
            "status",
        ])
        .output()
        .unwrap();
    assert!(watch.status.success());
    assert_eq!(String::from_utf8(watch.stdout).unwrap().lines().count(), 2);
    let mut child = command(c)
        .args(["--format", "jsonl", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"# script\ntable show 'default'\nroute get default 61\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().lines().count(), 2);
    let fail = command(c)
        .args([
            "--format",
            "jsonl",
            "-c",
            "table show missing",
            "-c",
            "status",
        ])
        .output()
        .unwrap();
    assert_eq!(fail.status.code(), Some(4));
    assert_eq!(String::from_utf8(fail.stdout).unwrap().lines().count(), 1);
    let keep = command(c)
        .args([
            "--format",
            "jsonl",
            "--keep-going",
            "-c",
            "table show missing",
            "-c",
            "status",
        ])
        .output()
        .unwrap();
    assert_eq!(keep.status.code(), Some(4));
    assert_eq!(String::from_utf8(keep.stdout).unwrap().lines().count(), 2);
    let output = root.path().join("report.json");
    good({
        let o = command(c)
            .args(["--output", output.to_str().unwrap(), "diagnostics"])
            .output()
            .unwrap();
        assert!(o.status.success());
        assert!(o.stdout.is_empty());
        Output {
            stdout: std::fs::read(&output).unwrap(),
            ..o
        }
    });
    let config = root.path().join("offline.json");
    let mut offline = manager.config.clone();
    offline.directory = root.path().join("must-not-exist");
    std::fs::write(&config, serde_json::to_vec(&offline).unwrap()).unwrap();
    good(run(c, &["config", "validate", config.to_str().unwrap()]));
    assert!(!offline.directory.exists());
    offline.listen = "bad".into();
    std::fs::write(&config, serde_json::to_vec(&offline).unwrap()).unwrap();
    assert!(!run(c, &["config", "validate", config.to_str().unwrap()])
        .status
        .success());
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let out = Command::new(env!("CARGO_BIN_EXE_mako_admin"))
            .args(["completion", shell])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(!out.stdout.is_empty());
    }
    manager.stop();
}
#[test]
fn daemon_cli_migration_wait_readonly_history_and_data_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let mut data = configs(root.path());
    let mut manager = manager_process::Manager::for_node(&data[0]);
    for cfg in &mut data {
        cfg.manager = Some(manager.connection.clone());
    }
    let mut nodes: Vec<_> = data.into_iter().map(node_process::Process::spawn).collect();
    for n in &nodes {
        n.wait_ready();
    }
    let c = &manager.connection;
    good(run(c, &["check"]));
    let result = good(run(
        c,
        &[
            "migration",
            "begin",
            "default",
            "",
            "inf",
            "0",
            "1",
            "--request-id",
            "880:1",
            "--wait",
        ],
    ));
    assert_eq!(result["outcome"], "committed");
    let before = good(run(c, &["status"]))["endpoints"][0]["metadata_revision"].clone();
    let status = good(run(c, &["migration", "status", "880:1"]));
    assert_eq!(status["outcome"], "committed");
    assert_eq!(status["phase"], "finished");
    let history = good(run(c, &["migration", "list", "--limit", "1"]));
    assert_eq!(history["migrations"].as_array().unwrap().len(), 1);
    assert!(history["next"].is_null());
    assert_eq!(
        good(run(c, &["status"]))["endpoints"][0]["metadata_revision"],
        before,
        "inspection must not record administrative delivery"
    );
    assert_eq!(
        good(run(c, &["route", "get", "default", "61"]))["routes"][0]["owner"],
        1
    );
    good(run(c, &["checkpoint", "shard", "1"]));
    let legacy = Command::new(env!("CARGO_BIN_EXE_mako_admin"))
        .args(["checkpoint", &nodes[1].address, "1"])
        .output()
        .unwrap();
    assert!(legacy.status.success());
    let late = run(c, &["migration", "abort", "880:1"]);
    assert_eq!(good(late)["outcome"], "committed");
    for n in &mut nodes {
        n.stop();
    }
    manager.stop();
}
#[test]
fn daemon_cli_replicated_follower_status_and_leader_failover() {
    let root = tempfile::tempdir().unwrap();
    let data = configs(root.path());
    let manifest = Manifest {
        workers: 1,
        nodes: 2,
        tables: data[0].tables.clone(),
        warehouses_per_shard: 0,
        peers: data[0].peers.clone(),
        replica_groups: BTreeMap::new(),
        durable_shards: true,
    };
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
        .map(|(i, a)| mako_runtime::node::ReplicaPeer {
            id: i as u16 + 1,
            address: a.clone(),
            endpoint: apps[i].clone(),
        })
        .collect();
    let configs: Vec<_> = (0..3)
        .map(|i| manager::Config {
            cluster: "admin-quorum".into(),
            listen: apps[i].clone(),
            directory: root.path().join(format!("manager-{i}")),
            create: true,
            manifest: manifest.clone(),
            replication: Some(manager::Replication {
                promotion: Default::default(),
                group: 7788,
                id: i as u16 + 1,
                listen: rafts[i].clone(),
                peers: peers.clone(),
            }),
        })
        .collect();
    struct Children(Vec<std::process::Child>);
    impl Drop for Children {
        fn drop(&mut self) {
            for c in &mut self.0 {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    let mut children = Children(
        configs
            .iter()
            .map(manager_process::spawn_listening)
            .collect(),
    );
    let connection = manager::Connection {
        cluster: "admin-quorum".into(),
        endpoints: apps.clone(),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        let o = run(&connection, &["health"]);
        if o.status.success() {
            break good(o);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    };
    let observations = status["endpoints"].as_array().unwrap();
    assert_eq!(
        observations.iter().filter(|s| s["ready"] == true).count(),
        1
    );
    assert!(observations.iter().all(|s| s["healthy"] == true));
    let leader = observations
        .iter()
        .position(|s| s["ready"] == true)
        .unwrap();
    let follower = (leader + 1) % 3;
    let follower_connection = manager::Connection {
        cluster: connection.cluster.clone(),
        endpoints: vec![apps[follower].clone()],
    };
    assert_eq!(
        good(run(&follower_connection, &["status"]))["endpoints"][0]["ready"],
        false
    );
    children.0[leader].kill().unwrap();
    let _ = children.0[leader].wait();
    assert_eq!(
        good(run(&connection, &["table", "show", "default"]))["id"],
        1,
        "authority reads fail over to the new leader"
    );
    assert_eq!(
        run(&connection, &["health"]).status.code(),
        Some(3),
        "health reports the unavailable configured endpoint"
    );
}

#[test]
fn history_settings_from_config_and_live_admin_survive_restart() {
    use mako_runtime::wire::{HistoryOptions, HistoryWindow};
    let root = tempfile::tempdir().unwrap();
    let mut cfg = configs(root.path()).remove(0);
    cfg.nodes = 1;
    cfg.peers.remove(&1);
    cfg.migration = false;
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    *history = HistoryOptions {
        window: Some(HistoryWindow::KeepAll),
        max_snapshot_age_seconds: Some(7200),
    };
    let mut server = node_process::Process::start(cfg.clone());
    let run = |address: &str, args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mako_admin"));
        cmd.args(["--format", "json", "history"])
            .args(args)
            .args(["--address", address])
            .output()
            .unwrap()
    };
    let status = good(run(&server.address, &["status", "0"]));
    assert_eq!(status["window"], "keep_all");
    assert_eq!(status["held_by"], "keep_all");
    assert_eq!(status["max_snapshot_age_seconds"], 7200);
    assert_eq!(status["open_snapshots"], 0);
    assert_eq!(status["cutoff"], "00000000000000000000000000000000");
    let largest = good(run(
        &server.address,
        &[
            "set",
            "0",
            "--window",
            "18446744073709",
            "--max-snapshot-age-seconds",
            "18446744073709551615",
        ],
    ));
    assert_eq!(largest["window"], u64::MAX / 1_000_000);
    assert_eq!(largest["max_snapshot_age_seconds"], u64::MAX);
    assert!(
        !run(&server.address, &["set", "0", "--window", "18446744073710"])
            .status
            .success()
    );
    assert_eq!(good(run(&server.address, &["status", "0"])), largest);
    let changed = good(run(
        &server.address,
        &[
            "set",
            "0",
            "--window",
            "0",
            "--max-snapshot-age-seconds",
            "3600",
        ],
    ));
    assert_eq!(changed["window"], 0);
    assert_eq!(changed["max_snapshot_age_seconds"], 3600);
    for args in [
        ["set", "0", "--max-snapshot-age-seconds", "0"],
        ["set", "0", "--window", "bogus"],
        ["set", "0", "--window", "18446744073709551615"],
    ] {
        assert!(!run(&server.address, &args).status.success());
    }
    server.stop();
    cfg.persistence.as_mut().unwrap().create = false;
    let mut restarted = node_process::Process::start(cfg);
    let status = good(run(&restarted.address, &["status", "0"]));
    assert_eq!(status["window"], 0);
    assert_eq!(status["max_snapshot_age_seconds"], 3600);
    assert_eq!(status["held_by"], "caught_up");
    assert_eq!(
        good(run(
            &restarted.address,
            &["set", "0", "--window", "keep_all"]
        ))["held_by"],
        "keep_all"
    );
    restarted.stop();
}

#[test]
fn history_config_and_wire_distinguish_default_zero_and_keep_all() {
    use mako_runtime::wire::{self, HistoryOptions, HistoryWindow};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.yaml");
    for (line, window) in [
        ("", None),
        ("  window: keep_all\n", Some(HistoryWindow::KeepAll)),
        ("  window: 0\n", Some(HistoryWindow::Seconds(0))),
        ("  window: 300\n", Some(HistoryWindow::Seconds(300))),
    ] {
        std::fs::write(
            &path,
            format!(
            "kind: rocksdb\ndirectory: ./data\nhistory:\n{line}  max_snapshot_age_seconds: 14400\n"
        ),
        )
        .unwrap();
        let EngineConfig::RocksDb { history, .. } =
            mako_runtime::configuration::read(&path).unwrap()
        else {
            panic!("expected rocksdb")
        };
        let expected = HistoryOptions {
            window,
            max_snapshot_age_seconds: Some(14400),
        };
        assert_eq!(history, expected);
        assert_eq!(
            wire::decode::<HistoryOptions>(&wire::encode(&history).unwrap()).unwrap(),
            expected
        );
        for sharded in [false, true] {
            assert_eq!(history.validate(sharded), Ok(()));
            let invalid = HistoryOptions {
                max_snapshot_age_seconds: Some(0),
                ..history
            };
            assert!(invalid.validate(sharded).is_err());
        }
    }
    for excess in [0, 1] {
        let seconds = u64::MAX / 1_000_000 + excess;
        std::fs::write(&path, format!(
            "kind: rocksdb\ndirectory: ./data\nhistory:\n  window: {seconds}\n  max_snapshot_age_seconds: {}\n",
            u64::MAX
        )).unwrap();
        let EngineConfig::RocksDb { history, .. } =
            mako_runtime::configuration::read(&path).unwrap()
        else {
            panic!("expected rocksdb")
        };
        assert_eq!(history.max_snapshot_age_seconds, Some(u64::MAX));
        assert_eq!(history.window, Some(HistoryWindow::Seconds(seconds)));
        assert_eq!(history.validate(false).is_ok(), excess == 0);
        assert_eq!(history.validate(true).is_ok(), excess == 0);
    }
    for invalid in ["window: -1", "window: everything", "max_snapshot_age: 10"] {
        std::fs::write(
            &path,
            format!("kind: rocksdb\ndirectory: ./data\nhistory:\n  {invalid}\n"),
        )
        .unwrap();
        assert!(mako_runtime::configuration::read::<EngineConfig>(&path).is_err());
    }
}
