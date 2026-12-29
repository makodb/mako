//! Freeze real participants between protocol steps, independently of the
//! coordinator driver's scheduling. The second shard owns the second table.
use super::*;
use mako_runtime::{client::Client, node::RunningNode};

fn shard(root: &Path, owner: u32) -> RunningNode {
    open_shard(root, owner, true)
}

fn open_shard(root: &Path, owner: u32, create: bool) -> RunningNode {
    let mut cfg = config(&root.join(owner.to_string()));
    cfg.owner = owner;
    cfg.nodes = 2;
    cfg.workers = 3;
    cfg.persistence.as_mut().unwrap().create = create;
    cfg.tables.push(mako_runtime::migration::TableSpec {
        id: 2,
        name: "other".into(),
        initial_owner: 1,
        ..cfg.tables[0].clone()
    });
    let EngineConfig::RocksDb { history, .. } = &mut cfg.engine else {
        unreachable!()
    };
    history.window = Some(wire::HistoryWindow::KeepAll);
    RunningNode::start(cfg).unwrap()
}

fn descriptor(a: &RunningNode, b: &RunningNode, t: u64) -> Transaction {
    let mut tx = transaction(&a.store.log, t);
    tx.members[0].endpoints = vec![a.address().to_owned()];
    tx.members.push(Member {
        owner: 1,
        lease: 1,
        endpoints: vec![b.address().to_owned()],
    });
    tx
}

fn exact_vote(node: &RunningNode, tx: &Transaction) -> (Record, mako_storage_api::Worker) {
    let store = &node.store;
    let mut worker = store.database.worker().unwrap();
    let id = store.owner as u16 + 1;
    let table = store
        .open(
            &mut worker,
            wire::TableKey {
                table: id.into(),
                warehouse: 0,
            },
            id,
        )
        .unwrap();
    let mut p = worker.begin_participant(0).unwrap();
    assert!(p
        .mutate(
            &table.tree,
            id,
            mako_storage_api::Mutation::Put,
            b"k",
            b"both",
            false
        )
        .unwrap());
    p.lock().unwrap();
    p.validate().unwrap();
    let rows = p.prepared_rows_for(tx.id, tx.commit_time).unwrap();
    assert_eq!(rows.len(), 1);
    p.retain();
    (
        Record::Prepare {
            transaction: tx.clone(),
            rows,
            receipt: None,
        },
        worker,
    )
}

fn install(node: &RunningNode, tx: &Transaction, mut worker: mako_storage_api::Worker) {
    complete(&node.store.log, tx);
    let mut p = worker.resume_participant().unwrap();
    p.install(tx.commit_time.timestamp()).unwrap();
    p.finish(true).unwrap();
}

fn client(a: &RunningNode, b: &RunningNode) -> Client {
    Client::new(
        a.network.clone(),
        std::collections::BTreeMap::from([(1, b.address().to_owned())]),
        wire::Stream { node: 0, worker: 2 },
        0,
        Duration::from_secs(5),
    )
    .unwrap()
}

fn remote() -> wire::Target {
    let mut t = local_target();
    t.owner = 1;
    t.log_id = 2;
    t.access.table.table = 2;
    t
}

#[test]
fn read_between_two_completes_is_refused_until_both_sides_are_installed() {
    let root = tempfile::tempdir().unwrap();
    let a = shard(root.path(), 0);
    let b = shard(root.path(), 1);
    let mut client = client(&a, &b);
    let mut reader = a.store.database.worker().unwrap();
    // Establish both participant services before installing manual intents.
    let before = a
        .store
        .read_snapshot_at(MakoTimestamp::new(5, 0, 1).unwrap())
        .unwrap();
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut reader, before.clone())
        .unwrap();
    assert!(tx.get(&remote(), b"k").unwrap().is_none());
    tx.abort().unwrap();
    let frozen = descriptor(&a, &b, 10);
    let at = frozen.commit_time.timestamp();
    a.store.log.apply(&Record::Begin(frozen.clone())).unwrap();
    let (vote_a, wa) = exact_vote(&a, &frozen);
    let (vote_b, wb) = exact_vote(&b, &frozen);
    a.store.log.apply(&vote_a).unwrap();
    b.store.log.apply(&vote_b).unwrap();
    a.store
        .log
        .apply(&Record::Decide {
            transaction: frozen.clone(),
            outcome: Outcome::Commit,
        })
        .unwrap();
    install(&a, &frozen, wa);
    assert_eq!(a.store.log.history(None).unwrap().oldest_unfinished, None);
    assert_eq!(
        b.store.log.history(None).unwrap().oldest_unfinished,
        Some(at)
    );
    assert!(
        matches!(b.store.read_snapshot_at(at),Err(e) if e.code==wire::ErrorCode::SnapshotTooOld)
    );
    let pin = a.store.read_snapshot_at(at).unwrap();
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut reader, pin.clone())
        .unwrap();
    assert_eq!(tx.get(&local_target(), b"k").unwrap().unwrap(), b"both");
    assert_eq!(
        tx.get(&remote(), b"k").unwrap_err().code,
        wire::ErrorCode::SnapshotTooOld
    );
    tx.abort().unwrap();
    install(&b, &frozen, wb);
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut reader, pin.clone())
        .unwrap();
    assert_eq!(tx.get(&remote(), b"k").unwrap().unwrap(), b"both");
    assert_eq!(tx.get(&local_target(), b"k").unwrap().unwrap(), b"both");
    tx.abort().unwrap();
    // Both sides were pinned before this decision, even though attempts
    // were rolled back between reads.
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut reader, before)
        .unwrap();
    assert_eq!(tx.get(&local_target(), b"k").unwrap(), None);
    assert_eq!(tx.get(&remote(), b"k").unwrap(), None);
    tx.abort().unwrap();
    for (node, vote) in [(&a, vote_a), (&b, vote_b)] {
        node.store
            .log
            .history(Some(wire::HistoryOptions {
                window: Some(wire::HistoryWindow::Seconds(0)),
                ..Default::default()
            }))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let status = node.store.log.history(None).unwrap();
            assert!(status.cutoff <= at);
            if status.cutoff == at {
                break;
            }
            assert!(Instant::now() < deadline, "{status:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        // A repeat of an authenticated vote remains a repeat at equality.
        let saved = node.store.log.lookup(frozen.id).unwrap().unwrap();
        assert_eq!(node.store.log.apply(&vote).unwrap(), saved);
    }
    drop(pin);
}

#[test]
fn a_late_first_vote_at_the_closed_time_cannot_commit_even_with_keep_all() {
    let root = tempfile::tempdir().unwrap();
    let a = shard(root.path(), 0);
    let b = shard(root.path(), 1);
    let frozen = descriptor(&a, &b, 20);
    let at = frozen.commit_time.timestamp();
    let mut client = client(&a, &b);
    let mut reader = a.store.database.worker().unwrap();
    let (vote, mut worker) = exact_vote(&b, &frozen);
    a.store.log.apply(&Record::Begin(frozen.clone())).unwrap();
    let pin = a.store.read_snapshot_at(at).unwrap();
    let mut read = client
        .begin_snapshot(a.store.clone(), &mut reader, pin.clone())
        .unwrap();
    assert_eq!(read.get(&remote(), b"k").unwrap(), None);
    read.abort().unwrap();
    assert_eq!(
        b.store.log.history(None).unwrap().cutoff,
        MakoTimestamp::ZERO
    );
    let pos = mako_runtime::node::Handle::from(&b)
        .raft_status()
        .unwrap()
        .applied;
    assert_eq!(
        b.store.log.apply(&vote).unwrap_err().code,
        wire::ErrorCode::Conflict
    );
    assert_eq!(
        mako_runtime::node::Handle::from(&b)
            .raft_status()
            .unwrap()
            .applied,
        pos
    );
    assert!(b.store.log.lookup(frozen.id).unwrap().is_none());
    a.store
        .log
        .apply(&Record::Decide {
            transaction: frozen.clone(),
            outcome: Outcome::Abort,
        })
        .unwrap();
    b.store
        .log
        .apply(&Record::Complete {
            transaction: frozen,
            outcome: Outcome::Abort,
        })
        .unwrap();
    worker.resume_participant().unwrap().finish(false).unwrap();
    let mut read = client
        .begin_snapshot(a.store.clone(), &mut reader, pin)
        .unwrap();
    assert_eq!(read.get(&remote(), b"k").unwrap(), None);
    read.abort().unwrap();
}

#[test]
fn an_empty_vote_must_also_clear_the_other_shards_cutoff() {
    let root = tempfile::tempdir().unwrap();
    let a = shard(root.path(), 0);
    let b = shard(root.path(), 1);
    let mut client = client(&a, &b);
    let mut worker = a.store.database.worker().unwrap();
    let mut seed = client.begin(a.store.clone(), &mut worker).unwrap();
    seed.mutate(&remote(), wire::Mutation::Put, b"k", b"seed")
        .unwrap();
    let seed_id = seed.id();
    seed.commit().unwrap();
    let committed = b
        .store
        .log
        .lookup(seed_id)
        .unwrap()
        .unwrap()
        .transaction
        .commit_time
        .timestamp();
    b.store
        .log
        .history(Some(wire::HistoryOptions {
            window: Some(wire::HistoryWindow::Seconds(0)),
            ..Default::default()
        }))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let floor = loop {
        let status = b.store.log.history(None).unwrap();
        if status.cutoff > committed {
            break status.cutoff;
        }
        assert!(Instant::now() < deadline, "{status:?}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        a.store.log.history(None).unwrap().cutoff,
        MakoTimestamp::ZERO
    );
    assert_eq!(floor.origin(), 1);
    let host = mako_runtime::node::Handle::from(&b);
    for (id, time) in [(10, committed), (11, floor)] {
        let mut tx = descriptor(&a, &b, id);
        tx.commit_time = CommitTime::new(time, tx.commit_time.term());
        let mut p = worker.begin_participant(0).unwrap();
        p.lock().unwrap();
        p.validate().unwrap();
        let rows = p.prepared_rows_for(tx.id, tx.commit_time).unwrap();
        assert!(rows.is_empty());
        p.retain();
        let vote = Record::Prepare {
            transaction: tx.clone(),
            rows,
            receipt: None,
        };
        a.store.log.apply(&Record::Begin(tx.clone())).unwrap();
        a.store.log.apply(&vote).unwrap();
        let before = host.raft_status().unwrap().applied;
        let error = b.store.log.apply(&vote).unwrap_err();
        assert_eq!(error.code, wire::ErrorCode::Conflict);
        assert!(error.message.contains("history cutoff"), "{error:?}");
        assert_eq!(host.raft_status().unwrap().applied, before);
        assert!(b.store.log.lookup(tx.id).unwrap().is_none());
        a.store
            .log
            .apply(&Record::Decide {
                transaction: tx.clone(),
                outcome: Outcome::Abort,
            })
            .unwrap();
        for node in [&a, &b] {
            node.store
                .log
                .apply(&Record::Complete {
                    transaction: tx.clone(),
                    outcome: Outcome::Abort,
                })
                .unwrap();
        }
        worker.resume_participant().unwrap().finish(false).unwrap();
    }
    // Only the local shard changes a row, but both votes must clear floor.
    let mut tx = client.begin(a.store.clone(), &mut worker).unwrap();
    assert_eq!(tx.get(&remote(), b"k").unwrap().unwrap(), b"seed");
    tx.mutate(&local_target(), wire::Mutation::Put, b"k", b"next")
        .unwrap();
    let id = tx.id();
    tx.commit().unwrap();
    let entry = a.store.log.lookup(id).unwrap().unwrap();
    assert_eq!(entry.transaction.members.len(), 2);
    assert!(entry.transaction.commit_time.timestamp() > floor);
    assert_eq!(
        entry.transaction,
        b.store.log.lookup(id).unwrap().unwrap().transaction
    );
}

#[test]
fn delayed_release_after_restart_cannot_remove_a_reused_pin_number() {
    use wire::{Message, PinAction::*, Reply};
    let root = tempfile::tempdir().unwrap();
    let at = MakoTimestamp::new(8, 0, 1).unwrap();
    let call = |node: &RunningNode, action| {
        let request = Message::SnapshotPin {
            owner: 1,
            timestamp: at,
            action,
        };
        match node
            .network
            .call(node.address(), request, Duration::from_secs(5))
            .unwrap()
        {
            Reply::SnapshotPin {
                owner: 1,
                timestamp,
                pin,
            } if timestamp == at => pin.map(|(id, age_limit)| {
                assert_eq!(age_limit, Duration::from_secs(600));
                id
            }),
            other => panic!("{other:?}"),
        }
    };
    let b = shard(root.path(), 1);
    let old = call(
        &b,
        Acquire {
            age: Duration::ZERO,
        },
    )
    .unwrap();
    drop(b);
    let b = open_shard(root.path(), 1, false);
    let current = call(
        &b,
        Acquire {
            age: Duration::from_secs(5),
        },
    )
    .unwrap();
    assert_eq!(current.id, old.id);
    assert_ne!(current.lease, old.lease);
    for action in [Check(old), Release(old)] {
        assert_eq!(
            call(&b, action).unwrap_err().code,
            wire::ErrorCode::SnapshotTooOld
        );
    }
    assert_eq!(call(&b, Check(current)).unwrap(), current);
    assert_eq!(b.store.log.history(None).unwrap().open_snapshots, 1);
    // Lose the client without a Release. A shard counts the age accrued
    // before its first contact, and cannot revive a pin by extending the age.
    for limit in [1, 600] {
        let status = b
            .store
            .log
            .history(Some(wire::HistoryOptions {
                max_snapshot_age_seconds: Some(limit),
                ..Default::default()
            }))
            .unwrap();
        assert_eq!(status.open_snapshots, 0);
    }
    for action in [
        Check(current),
        Acquire {
            age: Duration::from_secs(600),
        },
    ] {
        assert_eq!(
            call(&b, action).unwrap_err().code,
            wire::ErrorCode::SnapshotTooOld
        );
    }
}
