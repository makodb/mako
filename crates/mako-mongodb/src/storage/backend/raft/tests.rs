use super::*;
use crate::storage::Store;
use bson::{doc, Bson};
use raft_host::Peer;
use std::net::TcpListener;

fn configs(root: &Path) -> Vec<Config> {
    let sockets: Vec<_> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let peers: Vec<_> = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| Peer {
            id: i as u16,
            address: s.local_addr().unwrap().to_string(),
        })
        .collect();
    peers
        .iter()
        .map(|p| Config {
            group: 47,
            node: p.id,
            peers: peers.clone(),
            listen: p.address.clone(),
            directory: root.join(format!("raft-{}", p.id)),
            create: true,
            election_timeout: Duration::from_millis(550),
            heartbeat_interval: Duration::from_millis(40),
            rpc_timeout: Duration::from_millis(250),
            max_command_bytes: raft_host::MAX_COMMAND_BYTES,
            ..Config::default()
        })
        .collect()
}

fn open(root: &Path, config: Config) -> Arc<Store> {
    Store::open_group(&root.join(format!("db-{}", config.node)), config).unwrap()
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(25),
            "timed out waiting for replica group"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn primary(nodes: &[Option<Arc<Store>>]) -> usize {
    until(|| {
        nodes.iter().position(|node| {
            node.as_ref().is_some_and(|store| {
                let group = store.group().unwrap();
                let status = group.status();
                assert!(status.failure.is_none(), "{status:?}");
                status.is_leader && group.confirm(status.term, Duration::from_secs(2))
            })
        })
    })
}

fn insert(store: &Store, id: i32) -> crate::error::Result<Bson> {
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, |tx| {
        tx.insert("orders", "open", &doc! {"_id":id,"price":id})
    })
}

fn verify(nodes: &[Option<Arc<Store>>], id: i32) {
    for node in nodes.iter().flatten() {
        let mut worker = node.attach_worker().unwrap();
        let row = until(|| {
            let status = node.group().unwrap().status();
            assert!(status.failure.is_none(), "{status:?}");
            node.read_transaction(&mut worker, |tx| tx.get("orders", "open", &Bson::Int32(id)))
                .unwrap()
        });
        assert_eq!(row, doc! {"_id":id,"price":id});
    }
}

fn private_rows(nodes: &[Option<Arc<Store>>], create: bool) {
    for (i, node) in nodes.iter().enumerate() {
        let local = node.as_ref().unwrap().member_local().unwrap();
        let mut worker = local.attach_worker().unwrap();
        let row = doc! {"_id":1,"owner":i as i32};
        if create {
            local
                .transaction(&mut worker, |tx| tx.insert("local", "notes", &row))
                .unwrap();
        }
        assert_eq!(
            local
                .read_transaction(&mut worker, |tx| tx.get("local", "notes", &Bson::Int32(1)))
                .unwrap(),
            Some(row)
        );
    }
}

#[test]
fn quorum_replicates_documents_across_failover_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut configs = configs(root);
    let mut nodes: Vec<Option<Arc<Store>>> = std::thread::scope(|scope| {
        let workers: Vec<_> = configs
            .iter()
            .cloned()
            .map(|cfg| scope.spawn(move || open(root, cfg)))
            .collect();
        workers
            .into_iter()
            .map(|w| Some(w.join().unwrap()))
            .collect()
    });
    for config in &mut configs {
        config.create = false;
    }
    private_rows(&nodes, true);
    let leader = primary(&nodes);
    let original = nodes[leader].as_ref().unwrap();
    let term = original.group().unwrap().term();
    insert(original, 1).unwrap();
    verify(&nodes, 1);
    let follower = nodes[(leader + 1) % nodes.len()].as_ref().unwrap();
    assert_eq!(insert(follower, 2).unwrap_err().code, 189);
    drop(nodes[leader].take());
    let next = primary(&nodes);
    let promoted = nodes[next].as_ref().unwrap();
    assert!(promoted.group().unwrap().term() > term);
    insert(promoted, 2).unwrap();
    verify(&nodes, 2);
    // Compact every surviving voter's log, so the returning peer must
    // install a real document-store checkpoint before applying the suffix.
    for survivor in nodes.iter().flatten() {
        let group = survivor.group().unwrap();
        assert!(group.checkpoint_due(u64::MAX, 1));
        group.checkpoint().unwrap();
        assert!(!group.checkpoint_due(1, 1));
    }
    let cut = promoted.group().unwrap().status().checkpoint;
    assert!(cut.index > 0);
    insert(promoted, 4).unwrap();
    verify(&nodes, 4);
    nodes[leader] = Some(open(root, configs[leader].clone()));
    // A read spanning checkpoint installation correctly fails certification
    // against the new store generation. Wait for the published cut first.
    let group = nodes[leader].as_ref().unwrap().group().unwrap();
    until(|| {
        let status = group.status();
        assert!(status.failure.is_none(), "{status:?}");
        (status.checkpoint.index >= cut.index).then_some(())
    });
    assert_eq!(group.status().checkpoint, cut);
    verify(&nodes, 2);
    verify(&nodes, 4);
    private_rows(&nodes, false);
    drop(nodes);
    let reopen = configs[leader].clone();
    let restored: Vec<_> = configs
        .into_iter()
        .map(|cfg| Some(open(root, cfg)))
        .collect();
    verify(&restored, 1);
    verify(&restored, 2);
    verify(&restored, 4);
    private_rows(&restored, false);
    let next = primary(&restored);
    insert(restored[next].as_ref().unwrap(), 3).unwrap();
    verify(&restored, 3);
    drop(restored);
    let db = root.join(format!("db-{leader}"));
    std::fs::rename(db.join("member-local"), db.join("retained")).unwrap();
    let error = Store::open_group(&db, reopen)
        .err()
        .expect("private data is missing");
    assert_eq!(error.code, 2);
    assert!(!db.join("member-local").exists());
}
