#![cfg(feature = "s3-sim")]
use mako_runtime::{
    gateway_client::GatewayClient,
    log,
    node::{self, Config, EngineConfig},
    rpc::Network,
    wire::*,
};
use std::{path::Path, time::Duration};
use sto_rocksdb::Simulator;
#[path = "support/node_process.rs"]
mod node_process;
use node_process::Process;
#[path = "support/s3_journal.rs"]
mod journal;
#[path = "support/s3_recovery.rs"]
mod s3_recovery;

const TIMEOUT: Duration = Duration::from_secs(12);

fn scope() -> (Simulator, String) {
    let port = std::env::var("MAKO_S3_SIM_PORT").expect("use scripts/run_s3_sim.py");
    let prefix = format!("pilot-{}", std::process::id());
    (
        Simulator::new(port.parse().unwrap(), "mako-sim", &prefix).unwrap(),
        format!("{port}/mako-sim/{prefix}"),
    )
}

fn config(root: &Path, raft: bool) -> Config {
    let mut cfg: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.join("data")},
        "persistence":{"directory":root,"create":true,"sync_writes":true},
        "owner":0,"nodes":1,"listen":"127.0.0.1:0",
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    if raft {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = socket.local_addr().unwrap().to_string();
        cfg.replication = Some(node::ReplicaConfig {
            promotion: Default::default(),
            group: 77,
            id: 7,
            address: None,
            listen: listen.clone(),
            peers: vec![node::ReplicaPeer {
                id: 7,
                address: listen,
                endpoint: String::new(),
            }],
            directory: cfg.persistence.take().unwrap().directory,
            create: true,
            sync_writes: true,
        });
    }
    cfg
}

fn cloud(cfg: Config, spec: &str) -> Process {
    let child = Process::spawn_with_args(cfg, &[], &["--s3-sim", spec]);
    child.wait_ready();
    child
}

fn exercise(child: &Process, expected: Option<&[u8]>, next: &[u8], checkpoint: bool) {
    let mut client = GatewayClient::connect(child.address.clone(), TIMEOUT).unwrap();
    let target = client
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"key".to_vec(),
        })
        .unwrap();
    assert_eq!(
        client.get(target.clone(), b"key").unwrap().as_deref(),
        expected
    );
    client.put(target.clone(), b"key", next).unwrap();
    assert_eq!(client.get(target, b"key").unwrap().as_deref(), Some(next));
    if checkpoint {
        let r = Network::default()
            .call(&child.address, Message::Checkpoint { owner: 0 }, TIMEOUT)
            .unwrap();
        assert!(
            matches!(
                r,
                Reply::Checkpoint {
                    position: Ok(_),
                    ..
                }
            ),
            "{r:?}"
        );
    }
}

fn restart(cfg: &mut Config, path: &Path, masstree: bool) {
    if let Some(p) = &mut cfg.persistence {
        p.create = false;
    }
    if let Some(r) = &mut cfg.replication {
        r.create = false;
    }
    cfg.engine = EngineConfig::RocksDb {
        directory: path.into(),
        masstree,
    };
}

#[cfg(feature = "test-hooks")]
#[test]
fn interrupted_import_retries_only_private_cloud_generations() {
    use std::{fs, process::Command};
    let (sim, spec) = scope();
    for selected in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut cfg = config(root, false);
        let controller = sto_rocksdb::control_path(&root.join("data"));
        let path = root.join("config.json");
        fs::write(&path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let stop = |point: &str| {
            let output = Command::new(env!("CARGO_BIN_EXE_mako_node"))
                .arg("--config")
                .arg(&path)
                .args(["--exit-on-stdin-close", "--s3-sim", &spec])
                .env("STO_ROCKS_ADOPTION_CRASH", point)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(86), "{point}: {output:?}");
            assert!(controller.join("ADOPTING").is_file());
            assert!(!root.join("log").exists());
        };
        if selected {
            stop("selector");
            let marker = fs::read(controller.join("ADOPTING")).unwrap();
            let name = fs::read_to_string(controller.join("CURRENT")).unwrap();
            let error = node::RunningNode::start_s3(cfg, sim.clone()).err().unwrap();
            assert_eq!(error.code, ErrorCode::Invalid);
            assert!(error.message.contains("cloud writer not clean"), "{error}");
            assert!(controller.join(&name).with_extension("dirty").is_file());
            assert_eq!(fs::read(controller.join("ADOPTING")).unwrap(), marker);
            assert!(!root.join("log").exists());
        } else {
            for point in [
                "cloud-lease",
                "cloud-location-created",
                "cloud-location-written",
                "cloud-location",
                "cloud-fence-created",
                "cloud-fence-file",
                "cloud-dirty",
                "cloud-open",
                "cloud-copy",
                "cloud-flush",
                "cloud-fence-removed",
                "cloud-close",
                "cloud-dirty:2",
                "cloud-reopen",
                "cloud-generation",
                "cloud-parent",
            ] {
                stop(point);
                assert!(!controller.join("CURRENT").exists());
            }
            let mut child = cloud(cfg.clone(), &spec);
            exercise(&child, None, b"recovered", false);
            child.stop();
            drop(child);
            assert!(!controller.join("ADOPTING").exists());
            restart(&mut cfg, &root.join("data"), false);
            let mut cold = cloud(cfg, &spec);
            exercise(&cold, Some(b"recovered"), b"again", false);
            cold.stop();
        }
    }
}

fn cycle(raft: bool, masstree: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, raft);
    let (sim, spec) = scope();
    let mut initial = Process::start(cfg.clone());
    exercise(&initial, None, b"seed", true);
    initial.stop();
    drop(initial);
    restart(&mut cfg, &root.join("data"), false);
    let token = log::recovery_identity(&cfg).unwrap();
    let first = root.join("first");
    node::rebuild_s3(&cfg, &token, &first, sim.clone()).unwrap();
    restart(&mut cfg, &first, masstree);
    let mut child = cloud(cfg.clone(), &spec);
    exercise(&child, Some(b"seed"), b"100", true);
    child.stop();
    drop(child);
    let controller = sto_rocksdb::control_path(&first);
    let selected = std::fs::read_to_string(controller.join("CURRENT")).unwrap();
    assert!(selected.starts_with("s3-"));
    assert!(sto_rocksdb::Database::open_distributed(&first, 0, true).is_err());
    assert!(sto_rocksdb::Database::open_with_placement(
        &first,
        0,
        true,
        &[],
        sto_rocksdb::Placement::Simulation(sim.child("other").unwrap())
    )
    .is_err());
    restart(&mut cfg, &first, false);
    let mut child = cloud(cfg.clone(), &spec);
    exercise(&child, Some(b"100"), b"101", false);
    child.crash();
    drop(child);
    assert!(controller.join(&selected).with_extension("dirty").exists());
    std::fs::rename(&controller, root.join("lost")).unwrap();
    let second = root.join("second");
    let recovered = node::rebuild_s3(&cfg, &token, &second, sim.clone()).unwrap();
    assert!(recovered.index > 0);
    restart(&mut cfg, &second, masstree);
    let mut child = cloud(cfg.clone(), &spec);
    exercise(&child, Some(b"101"), b"rollback", false);
    child.stop();
    drop(child);
    let local = root.join("returned");
    log::rebuild(&cfg, &token, &local).unwrap();
    if !raft && !masstree {
        let root = sto_rocksdb::control_path(&local);
        let selected = std::fs::read_to_string(root.join("CURRENT")).unwrap();
        let error = sto_rocksdb::import_rebuilt_s3(
            &local,
            &root.join(&selected),
            Default::default(),
            &node::simulation_scope(&cfg, sim).unwrap(),
        )
        .unwrap_err();
        assert!(matches!(error, sto_rocksdb::Error::Corruption(reason)
            if reason.contains("cloud import position mismatch")));
        assert_eq!(
            std::fs::read_to_string(root.join("CURRENT")).unwrap(),
            selected
        );
    }
    restart(&mut cfg, &local, false);
    let mut child = Process::start(cfg);
    exercise(&child, Some(b"rollback"), b"local", true);
    child.stop();
}
#[test]
fn local_cutover_crash_rebuild_rollback() {
    cycle(false, false)
}
#[test]
fn raft_cutover_crash_rebuild_rollback() {
    cycle(true, false)
}
#[cfg(feature = "masstree-engine")]
#[test]
fn local_masstree_switch() {
    cycle(false, true)
}
#[cfg(feature = "masstree-engine")]
#[test]
fn raft_masstree_switch() {
    cycle(true, true)
}
#[test]
fn new_cloud_database_reopens() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = config(tmp.path(), false);
    let (sim, spec) = scope();
    let mut p = cloud(cfg.clone(), &spec);
    exercise(&p, None, b"written", false);
    p.stop();
    drop(p);
    restart(&mut cfg, &tmp.path().join("data"), false);
    let root = sto_rocksdb::control_path(&tmp.path().join("data"));
    let name = std::fs::read_to_string(root.join("CURRENT")).unwrap();
    let lease = root.join(&name).with_extension("lease");
    let hidden = root.join("held");
    std::fs::rename(&lease, &hidden).unwrap();
    let error = node::RunningNode::start_s3(cfg.clone(), sim).err().unwrap();
    assert_eq!(error.code, ErrorCode::Corruption, "{error}");
    assert!(!lease.exists() && !root.join(name).with_extension("dirty").exists());
    std::fs::rename(hidden, lease).unwrap();
    let mut p = cloud(cfg, &spec);
    exercise(&p, Some(b"written"), b"after", true);
    p.stop();
}

#[test]
fn simulator_node_links_one_stock_engine() {
    use std::process::Command;
    let binary = env!("CARGO_BIN_EXE_mako_node");
    let libraries = Command::new("ldd").arg(binary).output().unwrap();
    let deps = String::from_utf8(libraries.stdout).unwrap();
    assert!(libraries.status.success() && deps.contains("libaws-cpp-sdk-s3"));
    assert!(
        !deps.contains("librocksdb") && !deps.contains("not found"),
        "{deps}"
    );
    let symbols = Command::new("nm")
        .args(["-C", "--defined-only", binary])
        .output()
        .unwrap();
    assert!(symbols.status.success());
    let definitions = String::from_utf8(symbols.stdout).unwrap();
    assert_eq!(
        definitions
            .lines()
            .filter(|line| line.contains(" T rocksdb::GetRocksVersionAsString")
                && line.ends_with("(bool)"))
            .count(),
        1
    );
}

#[path = "support/manager_process.rs"]
mod manager_process;

#[test]
fn migration_control_and_exact_receipt_survive_rebuild() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, false);
    cfg.migration = true;
    cfg.listen = manager_process::listener()
        .local_addr()
        .unwrap()
        .to_string();
    cfg.peers.insert(0, cfg.listen.clone());
    let manager = manager_process::Manager::for_node(&cfg);
    cfg.manager = Some(manager.connection.clone());
    let (sim, spec) = scope();
    let mut initial = Process::start(cfg.clone());
    exercise(&initial, None, b"base", true);
    initial.stop();
    drop(initial);
    restart(&mut cfg, &root.join("data"), false);
    let token = log::recovery_identity(&cfg).unwrap();
    let first = root.join("first");
    node::rebuild_s3(&cfg, &token, &first, sim.clone()).unwrap();
    restart(&mut cfg, &first, false);
    let mut p = cloud(cfg.clone(), &spec);
    let replay = |p: &Process| {
        GatewayClient::with_identity(
            std::sync::Arc::new(Network::default()),
            p.address.clone(),
            1 << 63,
            1,
            TIMEOUT,
        )
        .unwrap()
    };
    let target = GatewayClient::connect(p.address.clone(), TIMEOUT)
        .unwrap()
        .resolve(RouteRequest {
            table: Some(1),
            name: None,
            warehouse: 0,
            key: b"key".to_vec(),
        })
        .unwrap();
    replay(&p).put(target.clone(), b"key", b"old").unwrap();
    exercise(&p, Some(b"old"), b"new", false);
    p.crash();
    drop(p);
    let second = root.join("second");
    node::rebuild_s3(&cfg, &token, &second, sim).unwrap();
    restart(&mut cfg, &second, cfg!(feature = "masstree-engine"));
    let mut p = cloud(cfg, &spec);
    // Duplicating the same committed request must not overwrite a newer value.
    for _ in 0..2 {
        replay(&p).put(target.clone(), b"key", b"old").unwrap();
    }
    exercise(&p, Some(b"new"), b"checked", true);
    p.stop();
}

#[path = "support/s3_isolation.rs"]
mod s3_isolation;
