use super::*;
use mako_runtime::{
    client::{checkpoint_pause, Client},
    manager::registry::{core, Action, Change},
    node::RunningNode,
    wire::{self, ErrorCode, Message, Reply, Stream},
};
use std::path::Path;

struct History(Option<tempfile::TempDir>);
impl History {
    fn new() -> Self {
        Self(Some(tempfile::tempdir().unwrap()))
    }
    fn path(&self) -> &Path {
        self.0.as_ref().unwrap().path()
    }
}
impl Drop for History {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let path = self.0.take().unwrap().keep();
            eprintln!(
                "preserving failed managed checkpoint history at {}",
                path.display()
            );
        }
    }
}
fn data(root: &Path) -> Vec<Config> {
    let mut configs = super::configs(root);
    let masstree = match std::env::var("MAKO_CHECKPOINT_ENGINE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
        Ok("masstree") => true,
        other => panic!("invalid checkpoint engine: {other:?}"),
    };
    for config in &mut configs {
        let EngineConfig::RocksDb {
            masstree: engine, ..
        } = &mut config.engine
        else {
            panic!("persistent engine")
        };
        *engine = masstree;
    }
    configs
}
fn checkpoint_client(node: &RunningNode) -> Client {
    // The live manager must supply remote destinations. A bootstrap map would
    // miss newly activated shards and retain retired ones.
    Client::new(
        node.network.clone(),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        Duration::from_secs(10),
    )
    .unwrap()
}
fn publish(manager: &manager_process::Manager, node: &RunningNode) {
    let registry = manager.connection.registry().unwrap();
    let reply = node
        .network
        .call(
            node.address(),
            Message::ShardRegistry {
                cluster: manager.connection.cluster.clone(),
                payload: wire::encode(&registry).unwrap(),
                retire: false,
            },
            Duration::from_secs(5),
        )
        .unwrap();
    assert!(
        matches!(reply, Reply::Migration { status: 0, .. }),
        "{reply:?}"
    );
}
fn change(manager: &manager_process::Manager, sequence: u64, action: Action) -> Change {
    let request = Change {
        client: 1099,
        sequence,
        expected_version: manager.connection.registry().unwrap().version,
        action,
    };
    wait_registry(|| {
        manager
            .connection
            .change(&request)
            .is_ok_and(|receipt| receipt.complete)
    });
    request
}
fn owners(client: &Client, node: &RunningNode) -> Vec<u32> {
    let cuts = client.checkpoint(node.store.clone()).unwrap();
    assert!(cuts.iter().all(|cut| cut.term > 0));
    assert_eq!(
        client.last_attempt_id().attempt,
        0,
        "maintenance started a transaction"
    );
    cuts.into_iter().map(|cut| cut.owner).collect()
}
fn route(key: &[u8]) -> RouteRequest {
    RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: key.to_vec(),
    }
}

#[test]
fn checkpoint_tracks_activation_drain_retirement_and_manager_recovery() {
    let root = History::new();
    let mut data = data(root.path());
    data[0].nodes = 1;
    data[0].peers.retain(|owner, _| *owner == 0);
    let mut manager = manager_process::Manager::for_node(&data[0]);
    for config in &mut data {
        config.manager = Some(manager.connection.clone());
    }
    let mut source = RunningNode::start(data[0].clone()).unwrap();
    wait_registry(|| source.ready());
    let client = checkpoint_client(&source);
    let mut rows =
        GatewayClient::connect(source.address().to_owned(), Duration::from_secs(5)).unwrap();
    let target = rows.resolve(route(b"key")).unwrap();
    rows.put(target.clone(), b"key", b"committed").unwrap();
    assert_eq!(owners(&client, &source), vec![0]);
    change(
        &manager,
        1,
        Action::Add {
            id: 1,
            endpoint: data[1].listen.clone(),
            replicas: None,
        },
    );
    publish(&manager, &source);
    // The joining endpoint is deliberately offline. It must not be contacted.
    assert_eq!(owners(&client, &source), vec![0]);
    data[1].nodes = 1;
    data[1].peers.clear();
    let mut peer = node_process::Process::start(data[1].clone());
    change(&manager, 2, Action::Activate(1));
    publish(&manager, &source);
    assert_eq!(owners(&client, &source), vec![0, 1]);
    change(&manager, 3, Action::Drain(1));
    publish(&manager, &source);
    assert_eq!(owners(&client, &source), vec![0, 1]);
    change(&manager, 4, Action::Remove(1));
    assert_eq!(
        manager.connection.registry().unwrap().phase(1),
        core::REMOVED
    );
    publish(&manager, &source);
    peer.stop();
    assert_eq!(owners(&client, &source), vec![0]);
    manager.call(mako_runtime::manager::CHECKPOINT, &[]);
    manager.crash();
    manager.restart();
    publish(&manager, &source);
    assert_eq!(owners(&client, &source), vec![0]);
    assert_eq!(
        rows.get(target, b"key").unwrap().as_deref(),
        Some(b"committed".as_slice())
    );
    drop(rows);
    drop(client);
    source.shutdown();
    drop(source);
    data[0].persistence.as_mut().unwrap().create = false;
    let config = root.path().join("reopen.json");
    std::fs::write(&config, serde_json::to_vec(&data[0]).unwrap()).unwrap();
    // Stopped migration owners retain their fences in the old process. Recover
    // storage in a new process, with a new runtime and the same saved identity.
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "checkpoint_managed::managed_checkpoint_recovery_child",
            "--exact",
            "--nocapture",
        ])
        .env("MAKO_CHECKPOINT_RECOVERY_CONFIG", config)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    manager.stop();
}

#[test]
fn checkpoint_refuses_complete_success_when_membership_changes_after_capture() {
    let root = History::new();
    let mut data = data(root.path());
    let mut manager = manager_process::Manager::for_node(&data[0]);
    for config in &mut data {
        config.manager = Some(manager.connection.clone());
    }
    let mut peer = node_process::Process::spawn(data[1].clone());
    let mut source = RunningNode::start(data[0].clone()).unwrap();
    peer.wait_ready();
    wait_registry(|| source.ready());
    let client = checkpoint_client(&source);
    assert_eq!(owners(&client, &source), vec![0, 1]);
    let pause = checkpoint_pause::arm(0).unwrap();
    let store = source.store.clone();
    let pending = std::thread::spawn(move || client.checkpoint(store));
    assert_eq!(pause.wait_reached(), (Some(0), vec![0, 1]));
    change(&manager, 1, Action::Drain(1));
    publish(&manager, &source);
    drop(pause);
    let error = pending.join().unwrap().unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(
        error
            .message
            .contains("topology changed after partial maintenance"),
        "{error}"
    );
    assert_eq!(owners(&checkpoint_client(&source), &source), vec![0, 1]);
    peer.stop();
    source.shutdown();
    manager.stop();
}

#[test]
fn managed_checkpoint_recovery_child() {
    let Ok(config) = std::env::var("MAKO_CHECKPOINT_RECOVERY_CONFIG") else {
        return;
    };
    let config: Config = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
    assert!(!config.persistence.as_ref().unwrap().create);
    let mut reopened = RunningNode::start(config).unwrap();
    wait_registry(|| reopened.ready());
    assert_eq!(owners(&checkpoint_client(&reopened), &reopened), vec![0]);
    let mut rows =
        GatewayClient::connect(reopened.address().to_owned(), Duration::from_secs(5)).unwrap();
    let target = rows.resolve(route(b"key")).unwrap();
    assert_eq!(
        rows.get(target, b"key").unwrap().as_deref(),
        Some(b"committed".as_slice())
    );
    drop(rows);
    reopened.shutdown();
}
