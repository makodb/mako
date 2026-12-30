#![cfg(feature = "s3-sim")]
//! Host-level faults run under the loopback harness in scripts/run_s3_sim.py.
use mako_runtime::{
    gateway_client::GatewayClient,
    node::{Config, EngineConfig},
    rpc::Network,
    wire::*,
};
use std::{fs, path::PathBuf, process::Command, time::Duration};
#[path = "support/node_process.rs"]
mod node_process;
use node_process::Process;

struct Fault(PathBuf);
impl Drop for Fault {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn recovery(config: &std::path::Path, args: &[&str]) {
    let result = Command::new(env!("CARGO_BIN_EXE_mako_s3_recovery"))
        .arg("--config")
        .arg(config)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn failed_checkpoint_keeps_the_old_authority_and_committed_tail() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let port = std::env::var("MAKO_S3_SIM_PORT").expect("use scripts/run_s3_sim.py");
    let fault = Fault(
        std::env::var_os("MAKO_S3_SIM_FAULT")
            .expect("use scripts/run_s3_sim.py")
            .into(),
    );
    let spec = format!("{port}/mako-sim/failure-{}", std::process::id());
    let mut cfg: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":dir.join("data")},
        "persistence":{"directory":dir,"create":true,"sync_writes":true},
        "owner":0,"nodes":1,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    let conf = dir.join("config.json");
    let token = dir.join("token");
    let timeout = Duration::from_secs(15);
    let check = |child: &Process| {
        Network::default().call(&child.address, Message::Checkpoint { owner: 0 }, timeout)
    };
    let connect = |p: &Process| {
        let c = GatewayClient::connect(p.address.clone(), timeout).unwrap();
        let t = c
            .resolve(RouteRequest {
                table: Some(1),
                name: None,
                warehouse: 0,
                key: b"k".to_vec(),
            })
            .unwrap();
        (c, t)
    };
    let mut p = Process::spawn_with_args(cfg.clone(), &[], &["--s3-sim", &spec]);
    p.wait_ready();
    let base = {
        let (mut c, t) = connect(&p);
        c.put(t, b"k", b"base").unwrap();
        match check(&p).unwrap() {
            Reply::Checkpoint {
                position: Ok((index, term)),
                ..
            } => raft_host::Position { index, term },
            other => panic!("checkpoint failed: {other:?}"),
        }
    };
    p.stop();
    drop(p);
    cfg.persistence.as_mut().unwrap().create = false;
    fs::write(&conf, serde_json::to_vec(&cfg).unwrap()).unwrap();
    recovery(
        &conf,
        &["--s3-sim", &spec, "enroll", token.to_str().unwrap()],
    );
    let p = Process::spawn_with_args(cfg.clone(), &[], &["--s3-sim", &spec]);
    p.wait_ready();
    {
        let (mut c, t) = connect(&p);
        c.put(t, b"k", b"saved").unwrap();
    }
    fs::write(&fault.0, "lost-manifest").unwrap();
    let failure = check(&p);
    assert!(
        matches!(
            failure,
            Ok(Reply::Checkpoint {
                position: Err(_),
                ..
            }) | Err(Error {
                code: ErrorCode::Transport,
                ..
            })
        ),
        "{failure:?}"
    );
    drop(p);
    // A fenced host may close the RPC before its error reply arrives.
    // Verify the actual durable trim authority even in that case.
    let log =
        raft_host::offline::Log::open(raft_host::offline::Mode::Local(raft_host::LocalConfig {
            directory: dir.join("log"),
            group: 0,
            create: false,
            initial_state: [0; 32],
            sync_writes: true,
        }))
        .unwrap();
    assert_eq!(log.verify_checkpoint().unwrap(), base);
    assert!(log.committed().index > base.index);
    drop(log);
    // The previous checkpoint and its committed suffix must still be usable
    // while all SST reads from the live store are denied.
    fs::write(&fault.0, "deny-sst").unwrap();
    let destination = dir.join("recovered");
    let status = Command::new(env!("CARGO_BIN_EXE_mako_s3_recovery"))
        .args([
            "--config",
            conf.to_str().unwrap(),
            "--s3-sim",
            &spec,
            "rebuild",
            token.to_str().unwrap(),
            destination.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!status.status.success());
    let selected =
        fs::read_to_string(sto_rocksdb::control_path(&destination).join("CURRENT")).unwrap();
    assert!(!selected.starts_with("s3-"));
    let local = dir.join("offline");
    recovery(
        &conf,
        &["rebuild", token.to_str().unwrap(), local.to_str().unwrap()],
    );
    cfg.engine = EngineConfig::RocksDb {
        history: Default::default(),
        directory: local,
        masstree: false,
    };
    let mut p = Process::start(cfg.clone());
    let (mut c, t) = connect(&p);
    assert_eq!(c.get(t, b"k").unwrap().unwrap(), b"saved");
    drop(c);
    p.stop();
    drop(p);
    // Force an SDK retry on a range request, then replay an older publication
    // against the abandoned generation while its replacement checkpoints.
    fs::write(&fault.0, "slow-down").unwrap();
    let next = dir.join("replacement");
    recovery(
        &conf,
        &[
            "--s3-sim",
            &spec,
            "rebuild",
            token.to_str().unwrap(),
            next.to_str().unwrap(),
        ],
    );
    assert!(!fault.0.exists());
    cfg.engine = EngineConfig::RocksDb {
        history: Default::default(),
        directory: next,
        masstree: false,
    };
    let mut p = Process::spawn_with_args(cfg.clone(), &[], &["--s3-sim", &spec]);
    p.wait_ready();
    let (mut c, t) = connect(&p);
    assert_eq!(c.get(t.clone(), b"k").unwrap().unwrap(), b"saved");
    c.put(t, b"k", b"new").unwrap();
    drop(c);
    fs::write(&fault.0, "replay").unwrap();
    let reply = check(&p);
    assert!(
        matches!(
            reply,
            Ok(Reply::Checkpoint {
                position: Ok(_),
                ..
            })
        ),
        "{reply:?}"
    );
    assert!(!fault.0.exists());
    p.stop();
    drop(p);
    fs::write(&conf, serde_json::to_vec(&cfg).unwrap()).unwrap();
    let mut p = Process::spawn_with_args(cfg, &[], &["--s3-sim", &spec]);
    p.wait_ready();
    let (mut c, t) = connect(&p);
    assert_eq!(c.get(t, b"k").unwrap().unwrap(), b"new");
    drop(c);
    p.stop();
    drop(p);
    // Even with an intact local MANIFEST, deny a remote metadata read.
    // Reopening must not roll a new epoch from the local copy.
    fs::write(&fault.0, "deny-manifest").unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_mako_s3_recovery"))
        .arg("--config")
        .arg(&conf)
        .args(["--s3-sim", &spec, "enroll"])
        .arg(dir.join("denied"))
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(!dir.join("denied").exists());
}
