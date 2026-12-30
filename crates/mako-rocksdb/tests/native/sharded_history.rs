use super::*;
use mako_rocksdb::{HistoryLimit, HistoryWindow, MakoTimestamp};
use retention::wait;

fn pair(root: &Path, accelerated: bool, create: bool) -> [DB; 2] {
    let peers = addresses(2)
        .into_iter()
        .enumerate()
        .map(|(i, a)| (i as u32, a))
        .collect();
    [0, 1].map(|owner| {
        let mut cfg = config(root, owner, &peers, accelerated && owner == 1, false);
        cfg.persistence.as_mut().unwrap().create = create;
        let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
            unreachable!()
        };
        history.window = Some(HistoryWindow::KeepAll);
        open_config(cfg)
    })
}

fn write(db: &DB, value: &[u8], delete: bool) {
    let cf = db.cf_handle("other").unwrap();
    let tx = db.transaction();
    tx.put(b"key", value).unwrap();
    tx.put_cf(cf, b"key", value).unwrap();
    if delete {
        tx.delete(b"gone").unwrap();
        tx.delete_cf(cf, b"gone").unwrap();
    } else {
        tx.put(b"gone", value).unwrap();
        tx.put_cf(cf, b"gone", value).unwrap();
    }
    tx.commit().unwrap();
}

fn check(db: &DB, value: &[u8]) {
    let cf = db.cf_handle("other").unwrap();
    let snapshot = db.snapshot();
    let local = db.cf_handle("default").unwrap();
    let batch = snapshot.multi_get_cf([(local, b"key"), (cf, b"key")]);
    assert_eq!(batch.len(), 2);
    for row in batch {
        assert_eq!(row.unwrap().unwrap(), value);
    }
    assert_eq!(snapshot.get(b"gone").unwrap(), None);
    assert_eq!(snapshot.get_cf(cf, b"gone").unwrap(), None);
}

fn stale_remote(db: &DB, at: MakoTimestamp) {
    let local = db.cf_handle("default").unwrap();
    let remote = db.cf_handle("other").unwrap();
    let snapshot = db.snapshot_at(at).unwrap();
    assert_eq!(snapshot.get(b"key").unwrap().unwrap(), b"before");
    for keys in [
        [(local, b"key"), (remote, b"key")],
        [(remote, b"key"), (local, b"key")],
    ] {
        let batch = snapshot.multi_get_cf(keys);
        assert_eq!(batch.len(), 2);
        for row in batch {
            assert_eq!(row.unwrap_err().kind(), ErrorKind::SnapshotTooOld);
        }
    }
    let mut it = snapshot.iterator_cf(remote, IteratorMode::End);
    assert_eq!(
        it.next().unwrap().unwrap_err().kind(),
        ErrorKind::SnapshotTooOld
    );
    assert!(it.next().is_none());
    let mut raw = snapshot.raw_iterator_cf(remote);
    raw.seek_to_first();
    assert!(!raw.valid());
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::SnapshotTooOld);
}

#[test]
fn pin_each_shard_on_first_use_and_reject_partial_batches() {
    pinned(false);
}

#[test]
#[cfg(feature = "masstree-engine")]
fn pin_a_remote_masstree_and_reject_partial_batches() {
    pinned(true);
}

fn pinned(accelerated: bool) {
    let root = Directory::new();
    let [local, remote] = pair(&root.0, accelerated, true);
    let cf = local.cf_handle("other").unwrap();
    write(&local, b"before", false);
    let snapshot = local.snapshot();
    let at = snapshot.timestamp().unwrap();
    assert_eq!(local.history_status().unwrap().oldest_snapshot, Some(at));
    assert_eq!(remote.history_status().unwrap().open_snapshots, 0);
    assert_eq!(snapshot.get_cf(cf, b"key").unwrap().unwrap(), b"before");
    assert_eq!(remote.history_status().unwrap().oldest_snapshot, Some(at));
    let mut opts = ReadOptions::default();
    opts.set_snapshot(&snapshot);
    let copy = opts.clone();
    drop((opts, snapshot));
    write(&local, b"between", false);
    write(&local, b"after", true);
    for db in [&local, &remote] {
        db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
        let status = wait(db, |s| s.cutoff >= at);
        assert_eq!(
            (status.cutoff, status.open_snapshots, status.held_by),
            (at, 1, HistoryLimit::OpenSnapshot)
        );
    }
    assert_eq!(local.get_opt(b"key", &copy).unwrap().unwrap(), b"before");
    assert_eq!(
        local.get_cf_opt(cf, b"gone", &copy).unwrap().unwrap(),
        b"before"
    );
    let rows = local
        .iterator_cf_opt(cf, copy.clone(), IteratorMode::End)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(remote.history_status().unwrap().open_snapshots, 1);
    local.set_history_window(HistoryWindow::KeepAll).unwrap();
    drop(copy);
    assert_eq!(local.history_status().unwrap().open_snapshots, 0);
    let cut = wait(&remote, |s| s.open_snapshots == 0 && s.cutoff > at).cutoff;
    remote.set_history_window(HistoryWindow::KeepAll).unwrap();
    stale_remote(&local, at);
    check(&local, b"after");
    drop((local, remote));

    let [local, remote] = pair(
        &root.0,
        !accelerated && cfg!(feature = "masstree-engine"),
        false,
    );
    assert_eq!(local.history_status().unwrap().cutoff, at);
    assert_eq!(remote.history_status().unwrap().cutoff, cut);
    stale_remote(&local, at);
    check(&local, b"after");
    write(&local, b"again", true);
    check(&local, b"again");
    assert_eq!(
        local
            .snapshot_at(cut)
            .unwrap()
            .get(b"key")
            .unwrap()
            .unwrap(),
        b"after"
    );
}

#[test]
fn failed_first_contact_discards_the_successful_part_of_a_batch() {
    let root = Directory::new();
    let [db, remote] = pair(&root.0, false, true);
    write(&db, b"before", false);
    let snapshot = db.snapshot();
    let local = db.cf_handle("default").unwrap();
    let other = db.cf_handle("other").unwrap();
    assert_eq!(snapshot.get(b"key").unwrap().unwrap(), b"before");
    assert_eq!(remote.history_status().unwrap().open_snapshots, 0);
    drop(remote);
    let rows = snapshot.multi_get_cf([(local, b"key"), (other, b"key")]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].as_ref().unwrap_err().kind(), ErrorKind::IOError);
    assert_eq!(rows[0], rows[1]);
}

#[test]
fn remote_expiry_revokes_buffers_and_drop_releases_both_pins() {
    let root = Directory::new();
    let [local, remote] = pair(&root.0, false, true);
    write(&local, b"before", false);
    let snapshot = local.snapshot();
    let at = snapshot.timestamp().unwrap();
    let mut buffered = snapshot.iterator(IteratorMode::Start);
    let mut raw = snapshot.raw_iterator_cf(local.cf_handle("other").unwrap());
    raw.seek_to_last();
    assert_eq!(raw.value(), Some(b"before".as_slice()));
    write(&local, b"after", true);
    remote
        .set_history_window(HistoryWindow::Seconds(0))
        .unwrap();
    let status = wait(&remote, |s| {
        s.oldest_snapshot_age_seconds >= Some(1) && s.cutoff == at
    });
    assert_eq!(status.oldest_snapshot, Some(at));
    remote.set_max_snapshot_age_seconds(1).unwrap();
    remote.set_max_snapshot_age_seconds(3600).unwrap();
    wait(&remote, |s| s.open_snapshots == 0 && s.cutoff > at);
    assert_eq!(
        snapshot.timestamp().unwrap_err().kind(),
        ErrorKind::SnapshotTooOld
    );
    assert_eq!(
        buffered.next().unwrap().unwrap_err().kind(),
        ErrorKind::SnapshotTooOld
    );
    assert!(buffered.next().is_none());
    assert!(!raw.valid());
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::SnapshotTooOld);
    drop((raw, buffered, snapshot));
    assert_eq!(local.history_status().unwrap().open_snapshots, 0);
    check(&local, b"after");
}

#[test]
#[cfg(feature = "native-fixtures")]
fn two_shards_reopen_after_kill_during_remote_advance() {
    let accelerated = cfg!(feature = "masstree-engine");
    retention::kill_at_advances(
        accelerated,
        |root| {
            let [local, remote] = pair(root, accelerated, true);
            write(&local, b"before", false);
            let at = local.snapshot().timestamp().unwrap();
            write(&local, b"after", true);
            std::fs::write(root.join("earlier"), at.to_be_bytes()).unwrap();
            remote
                .set_history_window(HistoryWindow::Seconds(0))
                .unwrap();
            std::thread::park();
            unreachable!();
        },
        |root| {
            let at = MakoTimestamp::from_be_bytes(
                std::fs::read(root.join("earlier"))
                    .unwrap()
                    .try_into()
                    .unwrap(),
            )
            .unwrap();
            let [local, remote] = pair(root, accelerated, false);
            assert_eq!(local.history_status().unwrap().cutoff, MakoTimestamp::ZERO);
            let cut = wait(&remote, |s| s.cutoff > at).cutoff;
            stale_remote(&local, at);
            check(&local, b"after");
            drop((local, remote));
            let raw = layout::reopen(&root.join("node-1/data"), true);
            let kept = retention::retained(&raw, "other", cut);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].0, b"key");
        },
    );
}

#[test]
fn an_empty_moved_range_keeps_its_copy_boundary_after_restart() {
    use mako_runtime::wire::{Message, Reply};
    use std::io::{Read, Write};
    let check_current = |db: &DB| {
        // The suffix starting at "m" moved to owner 1. A single current
        // batch now needs both owners, including absence at the boundary.
        let before = db.replica_status().unwrap().committed_index;
        eprintln!("start current multi_get over both owners");
        let batch = db.multi_get([b"z", b"a", b"m", b"z"]);
        eprintln!("end current multi_get over both owners");
        assert_eq!(
            batch,
            [
                Ok(Some(b"new owner".to_vec())),
                Ok(Some(b"still here".to_vec())),
                Ok(None),
                Ok(Some(b"new owner".to_vec())),
            ]
        );
        assert_eq!(db.replica_status().unwrap().committed_index, before);
    };
    let verify = |db: &DB, earlier, copied, phase| {
        assert_eq!(db.history_status().unwrap().cutoff, MakoTimestamp::ZERO);
        let prior = db.snapshot_at(earlier).unwrap();
        assert_eq!(prior.get(b"a").unwrap().unwrap(), b"still here");
        let error = prior.get(b"z").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SnapshotTooOld, "{phase} {error:?}");
        let mut page = prior.raw_iterator();
        page.seek_to_first();
        assert!(!page.valid());
        assert_eq!(page.status().unwrap_err().kind(), ErrorKind::SnapshotTooOld);
        assert_eq!(db.snapshot_at(copied).unwrap().get(b"z").unwrap(), None);
    };
    const RECOVER: &str = "MAKO_HISTORY_RECOVERED_MOVE";
    if let Some(config) = std::env::var_os(RECOVER) {
        let (config, earlier, copied): (Config, MakoTimestamp, MakoTimestamp) =
            serde_json::from_str(config.to_str().unwrap()).unwrap();
        let db = open_config(config);
        // Both shards must open before either can become ready. Our own
        // readiness only implies that the other shard answered HELLO.
        // Wait for the parent to confirm it can serve the historical read.
        std::io::stdin().read_exact(&mut [0]).unwrap();
        let route = mako_sharding::runtime::runtime()
            .node(0)
            .unwrap()
            .admission_view()
            .unwrap()
            .route(1, b"z")
            .unwrap();
        assert_eq!(route.grant.owner, 1);
        assert!(route.grant.ownership_version > 0);
        verify(&db, earlier, copied, "after restart");
        assert_eq!(db.get(b"z").unwrap().unwrap(), b"new owner");
        check_current(&db);
        return;
    }
    let root = Directory::new();
    let peers: BTreeMap<_, _> = addresses(2)
        .into_iter()
        .enumerate()
        .map(|(i, address)| (i as u32, address))
        .collect();
    let mut remote = config(&root.0, 1, &peers, cfg!(feature = "masstree-engine"), false);
    let mut local = config(&root.0, 0, &peers, false, false);
    let manager = manager_process::Manager::for_node(&remote);
    for cfg in [&mut remote, &mut local] {
        cfg.migration = true;
        cfg.manager = Some(manager.connection.clone());
        let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
            unreachable!()
        };
        history.window = Some(HistoryWindow::KeepAll);
    }
    let mut peer = Peer::spawn(&remote, &root.0, "node");
    let db = open_config(local.clone());
    peer.wait_ready();
    db.put(b"a", b"still here").unwrap();
    db.put(b"z", b"prior").unwrap();
    let earlier = db.snapshot().timestamp().unwrap();
    db.delete(b"z").unwrap();
    // The final pass has no row from which to infer the source clock.
    move_suffix(&manager);
    let copied = db.snapshot().timestamp().unwrap();
    verify(&db, earlier, copied, "after cutover");
    db.put(b"z", b"new owner").unwrap();
    check_current(&db);
    let call = |request| {
        Network::default()
            .call(&peers[&1], request, Duration::from_secs(30))
            .unwrap()
    };
    match call(Message::Checkpoint { owner: 1 }) {
        Reply::Checkpoint { owner: 1, position } => assert!(position.unwrap().0 > 0),
        other => panic!("{other:?}"),
    }
    drop((db, peer));
    local.persistence.as_mut().unwrap().create = false;
    remote.persistence.as_mut().unwrap().create = false;
    let mut peer = Peer::spawn(&remote, &root.0, "node");
    // Use a fresh coordinator process too. The runtime routing cache and
    // the connections to the killed owner must both be rebuilt from disk.
    let mut caller = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(
            RECOVER,
            serde_json::to_string(&(local, earlier, copied)).unwrap(),
        )
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    peer.wait_ready();
    caller.stdin.take().unwrap().write_all(&[1]).unwrap();
    assert!(caller.wait().unwrap().success());
    match call(Message::History {
        owner: 1,
        change: None,
    }) {
        Reply::History { owner: 1, status } => {
            assert_eq!(status.unwrap().cutoff, MakoTimestamp::ZERO)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn independent_shard_checkpoints_reach_new_voters_and_survive_elections() {
    use mako_runtime::wire::{Message, ReplicaSet, Reply};
    const WAIT: Duration = Duration::from_secs(30);
    let dir = Directory::new();
    let addrs = addresses(12);
    let apps = [&addrs[..3], &addrs[3..6]];
    let raft = [&addrs[6..9], &addrs[9..12]];
    let path = |shard, i| dir.0.join(format!("shard-{shard}-{i}"));
    let start = |shard: usize, i: usize, create| {
        let mut peers = BTreeMap::from([(0, apps[0][0].clone()), (1, apps[1][0].clone())]);
        peers.insert(shard as u32, apps[shard][i].clone());
        let mut cfg = config(&dir.0, shard as u32, &peers, false, false);
        let root = path(shard, i);
        cfg.engine = EngineConfig::RocksDb {
            directory: root.join("data"),
            masstree: shard == 1 && cfg!(feature = "masstree-engine"),
            history: mako_rocksdb::HistoryOptions {
                window: Some(HistoryWindow::KeepAll),
                ..Default::default()
            },
        };
        cfg.persistence = None;
        cfg.replica_groups = [0, 1]
            .into_iter()
            .map(|s| {
                (
                    s as u32,
                    ReplicaSet {
                        group: 4210 + s as u64,
                        endpoints: apps[s].to_vec(),
                    },
                )
            })
            .collect();
        cfg.replication = Some(ReplicaConfig {
            promotion: Default::default(),
            group: 4210 + shard as u64,
            id: i as u16 + 1,
            address: None,
            listen: raft[shard][i].clone(),
            peers: (0..3)
                .map(|j| ReplicaPeer {
                    id: j as u16 + 1,
                    address: raft[shard][j].clone(),
                    endpoint: apps[shard][j].clone(),
                })
                .collect(),
            directory: root,
            create,
            sync_writes: true,
        });
        DB::open_config(cfg).unwrap()
    };
    let leader = |nodes: &[Option<DB>; 3], after| {
        let deadline = Instant::now() + WAIT;
        loop {
            for (i, db) in nodes.iter().enumerate() {
                if let Some(db) = db {
                    if db.ready() {
                        if let Ok(status) = db.check_authority(Duration::from_millis(500)) {
                            if status.term > after {
                                return (i, status.term);
                            }
                        }
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "shard has no leader after term {after}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let mut nodes = [0, 1].map(|s| [Some(start(s, 0, true)), Some(start(s, 1, true)), None]);
    let leaders = nodes.each_ref().map(|n| leader(n, 0));
    let [a, b] = [0, 1].map(|s| nodes[s][leaders[s].0].as_ref().unwrap());
    write(a, b"before", false);
    let pin = a.snapshot();
    let at = pin.timestamp().unwrap();
    let cf = a.cf_handle("other").unwrap();
    assert_eq!(pin.get_cf(cf, b"gone").unwrap().unwrap(), b"before");
    write(a, b"after", true);
    let network = Network::default();
    let mut checkpoints = [0; 2];
    for (s, db) in [a, b].into_iter().enumerate() {
        db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
        assert_eq!(wait(db, |st| st.cutoff >= at).cutoff, at);
        let reply = network
            .call(
                &apps[s][leaders[s].0],
                Message::Checkpoint { owner: s as u32 },
                WAIT,
            )
            .unwrap();
        let Reply::Checkpoint { owner, position } = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(owner, s as u32);
        checkpoints[s] = position.unwrap().0;
    }
    drop(network);
    a.set_history_window(HistoryWindow::KeepAll).unwrap();
    drop(pin);
    let cut = wait(b, |s| s.cutoff > at).cutoff;
    b.set_history_window(HistoryWindow::KeepAll).unwrap();
    stale_remote(a, at);
    let tx = a.transaction();
    tx.put(b"key", b"suffix").unwrap();
    tx.put_cf(cf, b"key", b"suffix").unwrap();
    let id = tx.transaction_id().unwrap();
    tx.commit().unwrap();
    let end = [a, b].map(|db| db.check_authority(WAIT).unwrap().committed_index);
    for (s, shard) in nodes.iter_mut().enumerate() {
        assert!(end[s] > checkpoints[s]);
        shard[2] = Some(start(s, 2, true));
    }
    let verify = |nodes: &[[Option<DB>; 3]; 2]| {
        let deadline = Instant::now() + WAIT;
        for (s, shard) in nodes.iter().enumerate() {
            for db in shard.iter().flatten() {
                loop {
                    let status = db.replica_status().unwrap();
                    if status.healthy && status.applied_index >= end[s] {
                        break;
                    }
                    assert!(Instant::now() < deadline, "{status:?}");
                    std::thread::sleep(Duration::from_millis(20));
                }
                let status = db.history_status().unwrap();
                assert_eq!(status.cutoff, [at, cut][s]);
                assert_eq!(status.window, HistoryWindow::KeepAll);
            }
        }
    };
    let reads = |db: &DB| {
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        stale_remote(db, at);
        let at_cut = db.snapshot_at(cut).unwrap();
        assert_eq!(at_cut.get(b"key").unwrap().unwrap(), b"after");
        assert_eq!(
            at_cut
                .get_cf(db.cf_handle("other").unwrap(), b"key")
                .unwrap()
                .unwrap(),
            b"after"
        );
        check(db, b"suffix");
    };
    verify(&nodes);
    for (shard, (i, _)) in nodes.iter_mut().zip(leaders) {
        crash_handle(shard[i].take());
    }
    let (next, _) = leader(&nodes[0], leaders[0].1);
    leader(&nodes[1], leaders[1].1);
    reads(nodes[0][next].as_ref().unwrap());
    crash_handle(nodes);
    let mut nodes = [0, 1].map(|s| [0, 1, 2].map(|i| Some(start(s, i, false))));
    let (next, _) = leader(&nodes[0], 0);
    let (remote, term) = leader(&nodes[1], 0);
    verify(&nodes);
    reads(nodes[0][next].as_ref().unwrap());

    // The remote grant belongs to its original leader. Losing it must
    // revoke even a local page already buffered under the same lease.
    let [coordinators, participants] = &mut nodes;
    let db = coordinators[next].as_ref().unwrap();
    let snapshot = db.snapshot_at(cut).unwrap();
    let cf = db.cf_handle("other").unwrap();
    assert_eq!(snapshot.get_cf(cf, b"key").unwrap().unwrap(), b"after");
    let mut page = snapshot.raw_iterator();
    page.seek(b"key");
    assert_eq!(page.value(), Some(b"after".as_slice()));
    crash_handle(participants[remote].take());
    leader(participants, term);
    assert!(!page.valid());
    assert_eq!(page.value(), None);
    assert_eq!(page.status().unwrap_err().kind(), ErrorKind::IOError);
    drop((page, snapshot));
    reads(db);
    crash_handle(nodes);
    #[cfg(feature = "native-fixtures")]
    for (s, family) in ["default", "other"].into_iter().enumerate() {
        let read = |i| {
            let raw = layout::reopen(&path(s, i).join("data"), true);
            let meta = raw.cf_handle("__mako_internal_v2").unwrap();
            let mark = raw.get_cf(meta, [0, 16]).unwrap().unwrap();
            assert_eq!(&mark[..16], &[at, cut][s].to_be_bytes());
            let receipt = raw.get_cf(meta, [0, 17]).unwrap().unwrap();
            let history = raw.get_cf(meta, [0, 10, 7]).unwrap().unwrap();
            let versions = retention::retained(&raw, family, [at, cut][s]);
            assert_eq!(versions.len(), [5, 2][s]);
            (mark, receipt, history, versions)
        };
        let expected = read(0);
        assert_eq!(read(1), expected);
        assert_eq!(read(2), expected);
    }
}
