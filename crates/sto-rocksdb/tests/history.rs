use std::ops::Bound::*;
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_rocksdb::{
    distributed::{Prefix, Row},
    Database, Error, Position,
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
    };
    apply(
        1,
        vec![row(b"a\0", Some(b"one"), 10), row(b"z", Some(b"last"), 10)],
    )
    .unwrap();
    apply(
        2,
        vec![row(b"a\0", Some(b"three"), 30), row(b"z", None, 30)],
    )
    .unwrap();
    assert_eq!(
        db.snapshot_get(1, b"a\0", ts(25)).unwrap().value,
        Some(b"one".to_vec())
    );
    // A new positioned effect behind the head violates the log contract.
    assert!(matches!(
        apply(3, vec![row(b"a\0", Some(b"two"), 20)]),
        Err(Error::StaleCommitTime)
    ));
    assert!(db.is_fenced());
    drop(db);
    let db = Database::open_distributed(root.path().join("source"), 7, true).unwrap();
    assert_eq!(db.applied().unwrap(), Position { index: 2, term: 1 });
    assert_eq!(
        db.snapshot_get(1, b"a\0", ts(25)).unwrap().value,
        Some(b"one".to_vec())
    );
    // Time order is per key. An unrelated row may still arrive at 20.
    db.apply_distributed(
        Some(&Prefix {
            position: Position { index: 3, term: 1 },
            fingerprint: [3; 32],
        }),
        &[row(b"y", Some(b"two"), 20)],
        &Vec::new(),
    )
    .unwrap();
    assert_eq!(
        db.snapshot_get(1, b"y", ts(25)).unwrap().value,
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
        vec![b"z".as_slice(), b"y", b"a\0"]
    );
    let bounded = db
        .snapshot_scan(1, Included(b"a\0"), Excluded(b"y"), false, 10, ts(25))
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
    for n in [10, 30, 10, 30] {
        db.apply_distributed(None, &[row(b"k", Some(&[n as u8]), n)], &vec![])
            .unwrap();
    }
    for _ in 0..2 {
        assert!(matches!(
            db.apply_distributed(None, &[row(b"k", Some(&[20]), 20)], &vec![]),
            Err(Error::StaleCommitTime)
        ));
    }
    assert_eq!(
        db.snapshot_get(1, b"k", ts(25)).unwrap().value,
        Some(vec![10])
    );
    assert!(matches!(
        db.apply_distributed(None, &[row(b"k", Some(b"different"), 10)], &vec![]),
        Err(Error::Corruption(_))
    ));
    assert!(db.snapshot_get(1, b"k", ts(25)).is_err());
}

#[test]
fn binary_bounds_against_version_map_before_and_after_compaction_and_reopen() {
    use std::collections::BTreeMap;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let db = Database::open_distributed(&path, 7, false).unwrap();
    db.distributed_table(1).unwrap();
    let keys: &[&[u8]] = &[
        b"", b"\0", b"a", b"a\0", b"a\0\xff", b"ab", b"z", b"\xff", &[255; 32],
    ];
    let mut history = BTreeMap::<&[u8], Vec<Row>>::new();
    for n in 1..=4 {
        let rows = keys
            .iter()
            .enumerate()
            .filter(|(i, _)| n == 1 || i % 2 == 1)
            .map(|(i, &key)| {
                let bytes = [i as u8, n as u8];
                let r = row(key, ((i + n) % 3 != 0).then_some(&bytes), n as u32);
                history.entry(key).or_default().push(r.clone());
                r
            })
            .collect::<Vec<_>>();
        db.apply_distributed(
            Some(&Prefix {
                position: Position {
                    index: n as u64,
                    term: 1,
                },
                fingerprint: [n as u8; 32],
            }),
            &rows,
            &vec![],
        )
        .unwrap();
    }
    let bounds = [
        Unbounded,
        Included(keys[0]),
        Excluded(keys[0]),
        Excluded(keys[2]),
        Included(keys[3]),
        Excluded(keys[4]),
        Included(keys[7]),
        Excluded(keys[8]),
    ];
    let check = |db: &Database| {
        for t in 0..=5 {
            let mut live = Vec::new();
            for (&key, versions) in &history {
                let expected = versions
                    .iter()
                    .rev()
                    .find(|r| r.commit_time.timestamp() <= ts(t));
                let got = db.snapshot_get(1, key, ts(t)).unwrap();
                if let Some(r) = expected {
                    assert_eq!(&got, r);
                    if r.value.is_some() {
                        live.push(r.clone());
                    }
                } else {
                    assert_eq!(got.value, None);
                    assert_eq!(got.commit_time, CommitTime::ZERO);
                }
            }
            if t == 4 {
                assert_eq!(db.count(1).unwrap() as usize, live.len());
            }
            for lower in bounds {
                for upper in bounds {
                    let selected = live.iter().filter(|r| {
                        let k = r.key.as_slice();
                        let lo = match lower {
                            Unbounded => true,
                            Included(x) => k >= x,
                            Excluded(x) => k > x,
                        };
                        let hi = match upper {
                            Unbounded => true,
                            Included(x) => k <= x,
                            Excluded(x) => k < x,
                        };
                        lo && hi
                    });
                    for reverse in [false, true] {
                        let mut rows = selected.clone().cloned().collect::<Vec<_>>();
                        if reverse {
                            rows.reverse();
                        }
                        for limit in [1, 10] {
                            assert_eq!(
                                db.snapshot_scan(1, lower, upper, reverse, limit, ts(t))
                                    .unwrap(),
                                rows[..rows.len().min(limit)],
                                "at {t}, {lower:?}..{upper:?}, reverse {reverse}, limit {limit}"
                            );
                        }
                    }
                }
            }
        }
    };
    check(&db);
    db.flush(false).unwrap();
    db.disk_usage(1)
        .unwrap()
        .compact_range(b"", &[255; 33])
        .unwrap();
    check(&db);
    drop(db);
    let db = Database::open_distributed(&path, 7, false).unwrap();
    check(&db);
    db.apply_distributed(None, &[row(b"z", None, 100)], &vec![])
        .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    for reverse in [false, true] {
        let rows = if reverse {
            tx.reverse_scan(1, b"", None, 1)
        } else {
            tx.scan(1, b"", None, 1)
        }
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            tx.distributed_range_dependency(1, b"", None).unwrap(),
            ts(100)
        );
        assert_eq!(
            tx.distributed_range_dependency(1, b"", Some(b"z")).unwrap(),
            ts(4)
        );
    }
    assert!(matches!(
        db.snapshot_scan(1, Unbounded, Unbounded, false, 4097, ts(5)),
        Err(Error::InvalidCommand(_))
    ));
}

#[test]
fn catalog_and_rows_share_one_snapshot_even_during_table_creation() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path(), 1, false).unwrap();
    db.distributed_table(1).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut old = worker.begin_snapshot_read().unwrap();
    db.distributed_table(2).unwrap();
    let mut new = row(b"k", Some(b"new"), 1);
    new.table = 2;
    db.apply_distributed(None, &[new], &vec![]).unwrap();
    assert!(matches!(
        old.get_read_only(2, b"k"),
        Err(Error::UnknownTable(2))
    ));
    drop(old);
    let mut fresh = worker.begin_snapshot_read().unwrap();
    assert_eq!(fresh.get_read_only(2, b"k").unwrap(), Some(b"new".to_vec()));
}

#[test]
fn inclusive_maximum_key_and_exclusive_successor_preserve_binary_bounds() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path(), 1, false).unwrap();
    db.distributed_table(1).unwrap();
    let max_key = vec![255; sto_rocksdb::MAX_KEY_BYTES];
    let last = row(&max_key, Some(b"last"), 1);
    db.apply_distributed(None, &[row(b"", Some(b"first"), 1), last.clone()], &vec![])
        .unwrap();
    db.flush(false).unwrap();
    for reverse in [false, true] {
        let rows = db
            .snapshot_scan(1, Included(&max_key), Included(&max_key), reverse, 1, ts(1))
            .unwrap();
        assert_eq!(rows, std::slice::from_ref(&last));
        assert!(db
            .snapshot_scan(1, Excluded(&max_key), Unbounded, reverse, 1, ts(1))
            .unwrap()
            .is_empty());
    }
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let mut end = max_key.clone();
    end.push(0);
    let rows = tx.reverse_scan(1, &max_key, Some(&end), 1).unwrap();
    assert_eq!(rows, vec![(max_key, b"last".to_vec())]);
    assert!(tx.scan(1, &end, None, 1).unwrap().is_empty());
    assert!(matches!(tx.get(1, &end), Err(Error::TooLarge)));
}
