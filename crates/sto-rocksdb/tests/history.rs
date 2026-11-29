use std::ops::Bound::*;
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_rocksdb::{
    distributed::{Prefix, Row},
    Database, Position,
};
fn ts(n: u32) -> MakoTimestamp {
    MakoTimestamp::new(1 << 55, n, 7).unwrap()
}
fn row(key: &[u8], value: Option<&[u8]>, n: u32) -> Row {
    Row {
        table: 1,
        key: key.to_vec(),
        value: value.map(Vec::from),
        commit_time: CommitTime::new(ts(n), DistributedTerm::new(200 - n).unwrap()),
    }
}
#[test]
fn history_preserves_updates_tombstones_late_commits_and_checkpoint_recovery() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("source"), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let apply = |n, rows: Vec<Row>| {
        db.apply_distributed(
            Some(&Prefix {
                position: Position { index: n, term: 1 },
                fingerprint: [n as u8; 32],
            }),
            &rows,
            &vec![],
        )
        .unwrap()
    };
    apply(
        1,
        vec![row(b"a\0", Some(b"one"), 10), row(b"z", Some(b"last"), 10)],
    );
    apply(
        2,
        vec![row(b"a\0", Some(b"three"), 30), row(b"z", None, 30)],
    );
    assert_eq!(
        db.snapshot_get(1, b"a\0", ts(25)).unwrap().value,
        Some(b"one".to_vec())
    );
    // A late older commit changes an unclosed snapshot, without changing latest.
    apply(3, vec![row(b"a\0", Some(b"two"), 20)]);
    assert_eq!(
        db.snapshot_get(1, b"a\0", ts(25)).unwrap().value,
        Some(b"two".to_vec())
    );
    assert_eq!(
        db.snapshot_get(1, b"a\0", ts(35)).unwrap().value,
        Some(b"three".to_vec())
    );
    assert_eq!(db.snapshot_get(1, b"a\0", ts(9)).unwrap().value, None);
    assert_eq!(db.snapshot_get(1, b"z", ts(30)).unwrap().value, None);
    let before = db
        .snapshot_scan(1, Unbounded, Unbounded, true, 10, ts(25))
        .unwrap();
    assert_eq!(
        before.iter().map(|r| r.key.as_slice()).collect::<Vec<_>>(),
        vec![b"z".as_slice(), b"a\0"]
    );
    let bounded = db
        .snapshot_scan(1, Included(b"a\0"), Excluded(b"z"), false, 10, ts(25))
        .unwrap();
    assert_eq!(bounded.len(), 1);
    let checkpoint = root.path().join("checkpoint");
    db.create_checkpoint(&checkpoint, Position { index: 3, term: 1 })
        .unwrap();
    drop(db);
    let db = Database::open_distributed(root.path().join("source"), 7, true).unwrap();
    assert_eq!(
        db.snapshot_scan(1, Unbounded, Unbounded, true, 10, ts(25))
            .unwrap(),
        before
    );
    let target = Database::open_distributed(root.path().join("target"), 7, true).unwrap();
    target
        .publish_checkpoint(&checkpoint, Position { index: 3, term: 1 })
        .unwrap();
    assert_eq!(
        target
            .snapshot_scan(1, Unbounded, Unbounded, true, 10, ts(25))
            .unwrap(),
        before
    );
}
#[test]
fn history_replay_is_idempotent_and_conflicting_versions_fence() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    for n in [10, 30, 20, 20] {
        db.apply_distributed(None, &[row(b"k", Some(&[n as u8]), n)], &vec![])
            .unwrap();
    }
    assert_eq!(
        db.snapshot_get(1, b"k", ts(25)).unwrap().value,
        Some(vec![20])
    );
    assert!(db
        .apply_distributed(None, &[row(b"k", Some(b"different"), 20)], &vec![])
        .is_err());
    assert!(db.snapshot_get(1, b"k", ts(25)).is_err());
}
