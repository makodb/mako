#![cfg(feature = "s3-sim")]
//! A missing follower has to install a portable snapshot after the quorum
//! trims its journal. Every replica owns a separate simulator prefix.
use mako_runtime::{
    gateway_client::GatewayClient,
    log,
    node::{self, Config, ReplicaPeer},
    rpc::Network,
    wire::{Message, Reply, RouteRequest},
};
use std::{
    fs,
    net::TcpListener,
    path::Path,
    time::{Duration, Instant},
};

#[path = "support/node_process.rs"]
mod node_process;
#[path = "support/s3_recovery.rs"]
mod s3_recovery;
use node_process::Process;

const GROUP: u64 = 771;
const TIMEOUT: Duration = Duration::from_secs(25);
const ROWS: [(&[u8], &[u8]); 3] = [
    (b"before", b"base"),
    (b"point", b"during outage"),
    (b"suffix", b"after cut"),
];

fn config(root: &Path, peers: &[ReplicaPeer], i: usize, create: bool, masstree: bool) -> Config {
    let directory = root.join(i.to_string());
    serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":directory.join("data"),"masstree":masstree},
        "replication":{
            "directory":directory,"group":GROUP,"id":peers[i].id,"listen":peers[i].address,
            "peers":peers,"create":create,"sync_writes":true
        },
        "owner":0,"nodes":1,"listen":"127.0.0.1:0",
        "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap()
}

fn leader(network: &Network, nodes: &[Option<Process>], previous_term: u64) -> (usize, u64) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        for (i, node) in nodes.iter().enumerate() {
            let Some(node) = node else { continue };
            if let Ok(Reply::ReplicaStatus(s)) = network.call(
                &node.address,
                Message::ReplicaStatus,
                Duration::from_secs(1),
            ) {
                if s.group == Some(GROUP) && s.leader && s.healthy && s.term > previous_term {
                    return (i, s.term);
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "no quorum leader after term {previous_term}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn selected(root: &Path, i: usize) -> String {
    let control = root.join(i.to_string()).join("data.mako");
    let name = fs::read_to_string(control.join("CURRENT")).unwrap();
    assert!(name.starts_with("s3-"));
    let location = fs::read_to_string(control.join(&name).with_extension("location")).unwrap();
    let suffix = format!("/shard-0/raft-{GROUP}-{}/{name}", i + 1);
    assert!(
        location.contains(&suffix),
        "wrong replica placement: {location:?}"
    );
    name
}

fn transfer(masstree: bool, cloud_journal: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let port = std::env::var("MAKO_S3_SIM_PORT").expect("use scripts/run_s3_sim.py");
    let prefix = format!(
        "transfer-{}-{}",
        std::process::id(),
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches('.')
    );
    let spec = format!("{port}/mako-sim/{prefix}");
    let mut flags = vec!["--s3-sim", spec.as_str()];
    if cloud_journal {
        flags.extend(["--journal-s3-sim", &spec]);
    }
    let sockets: Vec<_> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let peers: Vec<_> = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| ReplicaPeer {
            id: i as u16 + 1,
            address: s.local_addr().unwrap().to_string(),
            endpoint: String::new(),
        })
        .collect();
    drop(sockets);
    let start = |i, create| {
        Process::spawn_with_args(config(root, &peers, i, create, masstree), &[], &flags)
    };
    let mut nodes: Vec<_> = (0..3).map(|i| Some(start(i, true))).collect();
    for child in nodes.iter().flatten() {
        child.wait_ready();
    }
    let network = Network::default();
    let (first, term) = leader(&network, &nodes, 0);
    let missing = (first + 1) % 3;
    let original = selected(root, missing);
    let address = nodes[first].as_ref().unwrap().address.clone();
    let mut client = GatewayClient::connect(address.clone(), TIMEOUT).unwrap();
    let route = RouteRequest {
        table: Some(1),
        name: None,
        warehouse: 0,
        key: b"point".to_vec(),
    };
    let target = client.resolve(route.clone()).unwrap();
    client.put(target.clone(), b"before", b"base").unwrap();
    nodes[missing].take().unwrap().stop();
    client
        .put(target.clone(), b"point", b"during outage")
        .unwrap();
    let position = match network
        .call(&address, Message::Checkpoint { owner: 0 }, TIMEOUT)
        .unwrap()
    {
        Reply::Checkpoint {
            position: Ok((index, term)),
            ..
        } => raft_host::Position { index, term },
        reply => panic!("checkpoint failed: {reply:?}"),
    };
    assert_eq!(position.term, term);
    client.put(target, b"suffix", b"after cut").unwrap();
    drop(client);

    // Readiness alone is insufficient. Require installation into a distinct
    // cloud generation on this follower and inspect its persisted boundary.
    let returned = start(missing, false);
    returned.wait_ready();
    let deadline = Instant::now() + TIMEOUT;
    while selected(root, missing) == original {
        assert!(
            Instant::now() < deadline,
            "follower did not install compacted snapshot"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    nodes[missing] = Some(returned);
    nodes[first].take().unwrap().crash();
    let (elected, _) = leader(&network, &nodes, term);
    assert_ne!(elected, first);
    let mut client =
        GatewayClient::connect(nodes[elected].as_ref().unwrap().address.clone(), TIMEOUT).unwrap();
    let target = client.resolve(route).unwrap();
    for (key, expected) in ROWS {
        assert_eq!(
            client.get(target.clone(), key).unwrap().as_deref(),
            Some(expected)
        );
    }
    // A new quorum commit requires the previously missing follower.
    client.put(target.clone(), b"new", b"quorum").unwrap();
    assert_eq!(
        client.get(target, b"new").unwrap().as_deref(),
        Some(b"quorum".as_slice())
    );
    drop(client);
    for node in nodes.iter_mut().flatten() {
        node.stop();
    }
    let cfg = config(root, &peers, missing, false, masstree);
    let base = sto_rocksdb::Simulator::new(port.parse().unwrap(), "mako-sim", &prefix).unwrap();
    let journal = node::journal_placement(&cfg, cloud_journal.then(|| base.clone())).unwrap();
    let offline = raft_host::offline::Log::open_with_placement(
        raft_host::offline::Mode::Replicated(raft_host::Config {
            directory: root.join(missing.to_string()).join("log"),
            group: GROUP,
            node: peers[missing].id,
            create: false,
            ..Default::default()
        }),
        &journal,
    )
    .unwrap();
    assert_eq!(offline.checkpoint_position(), Some(position));
    let committed = offline.committed();
    assert!(committed.index > position.index);
    drop(offline);

    // Enrollment must also work directly from the installed cloud generation.
    // Rebuild a local rollback target using only this member's own journal.
    let placement = node::application_placement(&cfg, Some(base)).unwrap();
    let rollback = root.join("rollback");
    if cloud_journal {
        let identity = root.join("identity.json");
        s3_recovery::run(&cfg, &flags, &identity, None);
        let output = s3_recovery::run(
            &cfg,
            &["--journal-s3-sim", &spec],
            &identity,
            Some(&rollback),
        );
        assert!(
            output.trim().ends_with(&format!(
                "through committed index {} term {}",
                committed.index, committed.term
            )),
            "{output}"
        );
    } else {
        let token = log::recovery_identity_with_placement(&cfg, placement.clone()).unwrap();
        assert_eq!(log::rebuild(&cfg, &token, &rollback).unwrap(), committed);
    }
    // The other surviving member might have won the election. Read the
    // recipient itself and its offline reconstruction, independently.
    for (path, placement) in [
        (root.join(missing.to_string()).join("data"), placement),
        (rollback, sto_rocksdb::Placement::Local),
    ] {
        let db = sto_rocksdb::Database::open_with_placement(
            path,
            0,
            true,
            &[sto_rocksdb::Table {
                id: 1,
                name: "rows".to_owned(),
            }],
            placement,
        )
        .unwrap();
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        for (key, expected) in ROWS {
            assert_eq!(tx.get(1, key).unwrap().as_deref(), Some(expected));
        }
    }
}

#[test]
fn direct_cloud_follower_installs_snapshot_and_votes_after_leader_loss() {
    transfer(false, false);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_cloud_follower_installs_snapshot_and_votes_after_leader_loss() {
    transfer(true, false);
}
#[test]
fn cloud_journal_follower_installs_snapshot_and_votes_after_leader_loss() {
    transfer(false, true);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_cloud_journal_follower_installs_snapshot_and_votes_after_leader_loss() {
    transfer(true, true);
}
