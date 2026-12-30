//! Mako book, "Embedded application replicas", "Promotion limits and status"
//! and "Replica identity and recovery". Stop replicas before native inspection.
#![cfg(feature = "native-fixtures")]

mod model;

use mako_rocksdb::{
    ErrorKind, HistoryWindow, IteratorMode, MakoTimestamp, MembershipChange, Options, ReplicaPeer,
    ReplicaStatus, ReplicationOptions, Snapshot, DB,
};
use model::{Rng, Rows};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);

fn peer(id: u16) -> ReplicaPeer {
    ReplicaPeer {
        id,
        raft_address: mako_test_ports::address(),
        transaction_address: mako_test_ports::address(),
    }
}

fn open(root: &Path, cfg: &ReplicationOptions, create: bool) -> DB {
    let mut opts = Options::default();
    opts.create_if_missing(create);
    opts.set_history_window(HistoryWindow::KeepAll);
    opts.set_replication(cfg.clone()).unwrap();
    DB::open(&opts, root.join(cfg.replica_id.to_string())).unwrap()
}

fn check(view: &Snapshot<'_>, rows: &Rows) {
    let actual = model::scan(view.iterator(IteratorMode::Start));
    assert_eq!(
        &actual,
        rows,
        "leader view at {:?}",
        view.timestamp().unwrap()
    );
}

fn edit(db: &DB, rows: &mut Rows, rng: &mut Rng) {
    let key = vec![rng.pick(8) as u8];
    if rng.pick(4) == 0 {
        db.delete(&key).unwrap();
        rows.remove(&key);
    } else {
        let value = rng.next().to_le_bytes().to_vec();
        db.put(&key, &value).unwrap();
        rows.insert(key, value);
    }
}

fn wait(db: &DB, until: impl Fn(&ReplicaStatus) -> bool) -> ReplicaStatus {
    let start = Instant::now();
    loop {
        let s = db.replica_status().unwrap();
        if until(&s) {
            return s;
        }
        assert!(start.elapsed() < WAIT, "no progress: {s:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn add(
    root: &Path,
    db: &DB,
    id: u16,
    rows: &mut Rows,
    rng: &mut Rng,
    scale: usize,
) -> (ReplicationOptions, DB, Option<mako_rocksdb::Error>) {
    let s = db.check_authority(WAIT).unwrap();
    let tx = db.transaction();
    tx.put(b"in-flight", id.to_be_bytes()).unwrap();
    let (cfg, learner, refusal) = thread::scope(|scope| {
        // An already admitted transaction spans the start of the add. Continue
        // through the same handle during the transfer and promotion.
        let writer = scope.spawn(|| {
            thread::sleep(Duration::from_millis(10));
            tx.commit().unwrap();
            rows.insert(b"in-flight".to_vec(), id.to_be_bytes().to_vec());
            for _ in 0..6 * scale {
                edit(db, rows, rng);
            }
        });
        let added = db
            .change_membership(
                s.term,
                s.membership_index,
                MembershipChange::AddPeer(peer(id)),
                WAIT,
            )
            .unwrap();
        assert_eq!(added.learners, [id]);
        let gap = added.learner_status.iter().find(|g| g.id == id).unwrap();
        assert!(gap.offline && !gap.ready, "unstarted learner: {gap:?}");
        assert_eq!(gap.matched, 0);
        assert_eq!(gap.entries_behind, gap.last);
        let refusal = (id == 2).then(|| {
            let err = db
                .change_membership(
                    added.term,
                    added.membership_index,
                    MembershipChange::Promote(id),
                    Duration::from_millis(150),
                )
                .unwrap_err();
            eprintln!("offline promotion: {err}");
            // Inspect the committed configuration before any retry, even
            // when the reported outcome is uncertain. Check the reason below
            // after exercising the remaining writes and restarts.
            let current = db.check_authority(WAIT).unwrap();
            assert_eq!(current.membership_index, added.membership_index);
            assert_eq!(current.voters, [1]);
            assert_eq!(current.membership_confirmed, 1);
            assert!(current.membership_confirmation_index >= current.membership_index);
            assert_eq!(current.learners, [id]);
            assert!(current.learner_status[0].offline);
            err
        });
        let cfg = added.learner_options(id).unwrap();
        let learner = open(root, &cfg, true);
        let promoted = db
            .change_membership(
                added.term,
                added.membership_index,
                MembershipChange::Promote(id),
                WAIT,
            )
            .unwrap();
        assert!(
            promoted.voters.contains(&id) && promoted.learners.is_empty(),
            "{promoted:?}"
        );
        assert!(
            promoted.membership_confirmed > promoted.voters.len() / 2,
            "{promoted:?}"
        );
        assert!(promoted.membership_confirmation_index >= promoted.membership_index);
        writer.join().unwrap();
        (cfg, learner, refusal)
    });
    check(&db.snapshot(), rows);
    (cfg, learner, refusal)
}

fn agree(members: &[&DB], group: u64, voters: &[u16], removed: &[u16], through: u64) {
    assert_eq!(members.len(), voters.len());
    for (db, id) in members.iter().zip(voters) {
        let status = wait(db, |s| s.applied_index >= through && s.healthy);
        assert_eq!(status.replica_id, Some(*id));
        assert_eq!(status.group_id, Some(group));
        assert_eq!(status.voters, voters);
        assert_eq!(status.removed, removed);
        assert!(status.learners.is_empty());
        assert!(
            status.stalled.is_none() && !status.awaiting_snapshot,
            "{status:?}"
        );
    }
}

// Followers cannot serve a DB read. The book specifies an offline reader:
// raw key, then 16-byte descending HLC, with a plain metadata family that
// need not be opened. Use only the public read-only RocksDB API.
fn stopped(path: &Path, at: MakoTimestamp, original: &Rows, latest: &Rows) {
    fn key(bytes: &[u8], timestamped: bool) -> &[u8] {
        if timestamped {
            &bytes[..bytes.len() - 16]
        } else {
            bytes
        }
    }
    let mut opts = rocksdb::Options::default();
    opts.set_comparator_with_ts(
        "mako.Hlc128BE.v1",
        16,
        Box::new(|a, b| {
            key(a, true)
                .cmp(key(b, true))
                .then_with(|| b[b.len() - 16..].cmp(&a[a.len() - 16..]))
        }),
        Box::new(|a, b| a.cmp(b)),
        Box::new(|a, a_ts, b, b_ts| key(a, a_ts).cmp(key(b, b_ts))),
    );
    let db = rocksdb::DB::open_cf_descriptors_read_only(
        &rocksdb::Options::default(),
        path,
        [rocksdb::ColumnFamilyDescriptor::new("default", opts)],
        false,
    )
    .unwrap();
    for (time, expected) in [(at, original), (MakoTimestamp::MAX, latest)] {
        let mut read = rocksdb::ReadOptions::default();
        read.set_timestamp(time.to_be_bytes());
        let mut actual = Rows::new();
        for entry in db.iterator_opt(rocksdb::IteratorMode::Start, read) {
            let (k, v) = entry.unwrap();
            match v[28] {
                0 => assert_eq!(v.len(), 29),
                1 => assert!(actual.insert(k.into_vec(), v[29..].to_vec()).is_none()),
                tag => panic!("invalid row tag {tag}"),
            }
        }
        assert_eq!(&actual, expected, "local rows in {path:?} at {time:?}");
    }
}

// All handles must be closed before inspecting a native directory. Check both
// sides of the restart, so a later recovery cannot hide a divergent member.
fn stop_and_check(
    members: [DB; 3],
    root: &Path,
    at: MakoTimestamp,
    original: &Rows,
    latest: &Rows,
) {
    drop(members);
    for id in [1, 2, 4] {
        stopped(&root.join(id.to_string()), at, original, latest);
    }
}

#[test]
fn grow_replace_and_restart() {
    model::run("growth", |root, rng, scale| {
        // Exercise the full nine-second grace concurrently with the main group.
        let separate = ReplicationOptions {
            group_id: rng.next().max(1),
            replica_id: 5,
            initial_voters: vec![5, 6, 7],
            peers: (5..=7).map(peer).collect(),
        };
        let first = ReplicationOptions {
            group_id: rng.next().max(1),
            replica_id: 1,
            initial_voters: vec![1],
            peers: vec![peer(1)],
        };
        let (db, (isolated, since)) = thread::scope(|scope| {
            let other = scope.spawn(|| (open(root, &separate, true), Instant::now()));
            (open(root, &first, true), other.join().unwrap())
        });
        let group = db.replica_status().unwrap().group_id.unwrap();
        assert_ne!(group, 0);
        let mut rows = Rows::new();
        db.put(b"in-flight", b"initial").unwrap();
        rows.insert(b"in-flight".to_vec(), b"initial".to_vec());
        let original = rows.clone();
        let held = db.snapshot();
        let at = held.timestamp().unwrap();

        let (second, two, refusal) = add(root, &db, 2, &mut rows, rng, scale);
        check(&held, &original);
        let (_, three, _) = add(root, &db, 3, &mut rows, rng, scale);
        check(&held, &original);
        drop(held);
        let before = db.check_authority(WAIT).unwrap().committed_index;
        agree(&[&db, &two, &three], group, &[1, 2, 3], &[], before);

        drop(two);
        stopped(&root.join("2"), at, &original, &rows);
        for _ in 0..5 * scale {
            edit(&db, &mut rows, rng);
        }
        // Lower the limit after the writes so they share one automatic cut.
        db.set_checkpoint_bytes(2048).unwrap();
        let cut = wait(&db, |s| {
            s.checkpoint_index > before
                && !s.checkpointing
                && s.peer_errors.get(&2).is_some_and(|why| !why.is_empty())
        });
        eprintln!("away voter: {:?}", cut.peer_errors[&2]);
        db.set_checkpoint_bytes(1 << 20).unwrap();
        let two = open(root, &second, false);
        let caught = wait(&two, |s| {
            s.applied_index >= cut.committed_index && s.healthy
        });
        assert!(
            caught
                .installed_snapshot_index
                .is_some_and(|i| i >= cut.checkpoint_index),
            "{caught:?}"
        );

        let (fourth, four, _) = add(root, &db, 4, &mut rows, rng, scale);
        let s = db.check_authority(WAIT).unwrap();
        agree(
            &[&db, &two, &three, &four],
            group,
            &[1, 2, 3, 4],
            &[],
            s.committed_index,
        );
        drop(three);
        stopped(&root.join("3"), at, &original, &rows);
        let removed = db
            .change_membership(
                s.term,
                s.membership_index,
                MembershipChange::Remove(3),
                WAIT,
            )
            .unwrap();
        let reused = db
            .change_membership(
                removed.term,
                removed.membership_index,
                MembershipChange::AddPeer(peer(3)),
                WAIT,
            )
            .unwrap_err();
        assert_eq!(reused.kind(), ErrorKind::InvalidArgument);
        edit(&db, &mut rows, rng);
        let final_index = db.check_authority(WAIT).unwrap().committed_index;
        agree(&[&db, &two, &four], group, &[1, 2, 4], &[3], final_index);
        stop_and_check([db, two, four], root, at, &original, &rows);

        // Restart each member from its own original options, including stale seeds.
        let members = thread::scope(|scope| {
            [first, second, fourth]
                .map(|cfg| scope.spawn(move || open(root, &cfg, false)))
                .map(|handle| handle.join().unwrap())
        });
        let election = Instant::now();
        let leader = loop {
            if let Some(db) = members.iter().find(|m| m.ready()) {
                break db;
            }
            assert!(
                election.elapsed() < Duration::from_secs(8),
                "no leader after restart: {:?}",
                members.each_ref().map(|m| m.replica_status().unwrap())
            );
            thread::sleep(Duration::from_millis(20));
        };
        let status = leader.check_authority(WAIT).unwrap();
        assert!(status.applied_index >= final_index);
        check(&leader.snapshot(), &rows);
        check(&leader.snapshot_at(at).unwrap(), &original);
        edit(leader, &mut rows, rng);
        check(&leader.snapshot(), &rows);
        let through = leader.check_authority(WAIT).unwrap().committed_index;
        agree(&members.each_ref(), group, &[1, 2, 4], &[3], through);
        stop_and_check(members, root, at, &original, &rows);

        eprintln!("all replicas match the model at {at:?} and after restart");
        thread::sleep(Duration::from_millis(9100).saturating_sub(since.elapsed()));
        let s = isolated.replica_status().unwrap();
        eprintln!("no leader: {:?}", s.stalled);
        assert!(!s.healthy && !s.serving && !isolated.ready(), "{s:?}");
        assert!(s.contact_age_ms.is_none(), "{s:?}");
        assert!(
            s.stalled
                .as_deref()
                .is_some_and(|why| why.contains("leader") || why.contains("majority")),
            "{s:?}"
        );

        let err = refusal.unwrap();
        assert_eq!(err.kind(), ErrorKind::Busy, "{err}");
        assert!(
            ["offline", "entries", "bytes"]
                .iter()
                .all(|word| err.to_string().contains(word)),
            "no reason for blocked promotion: {err}"
        );
    });
}
