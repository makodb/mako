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

fn prefix(index: u64) -> Prefix {
    Prefix {
        position: Position { index, term: 1 },
        fingerprint: [index as u8; 32],
    }
}

#[test]
fn inclusive_cut_preserves_anchors_even_with_an_adjacent_origin_and_zeroed_suffixes() {
    use mako_rocksdb_store::{BlockLayout, RocksBlobs};
    use std::sync::Arc;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let cut = ts(20);
    let next = cut.with_origin(8).unwrap();
    let mut later = row(b"a", None, 20);
    later.commit_time = CommitTime::new(next, DistributedTerm::new(1).unwrap());
    let mut restored = row(b"d", Some(b"back"), 20);
    restored.commit_time = later.commit_time;
    let mut new = row(b"e", Some(b"new"), 20);
    new.commit_time = later.commit_time;
    let initial = [b"a", b"b", b"c", b"d"].map(|k| row(k, Some(b"old"), 10));
    let live = row(b"a", Some(b"at"), 20);
    db.apply_distributed(Some(&prefix(1)), &initial, &vec![])
        .unwrap();
    db.flush(false).unwrap();
    db.apply_distributed(
        Some(&prefix(2)),
        &[live.clone(), row(b"c", None, 20), row(b"d", None, 20)],
        &vec![],
    )
    .unwrap();
    db.apply_distributed(
        Some(&prefix(3)),
        &[later, restored.clone(), new.clone()],
        &vec![],
    )
    .unwrap();
    db.apply_history(&prefix(4), cut, &vec![]).unwrap();
    db.apply_history(&prefix(4), cut, &vec![]).unwrap();

    let check = |db: &Database| {
        assert_eq!(db.history_cutoff(), cut);
        assert!(
            matches!(db.snapshot_get(1, b"x", ts(19)), Err(Error::SnapshotTooOld { requested, cutoff }) if requested == ts(19) && cutoff == cut)
        );
        assert_eq!(db.snapshot_get(1, b"a", cut).unwrap(), live);
        assert_eq!(db.snapshot_get(1, b"b", cut).unwrap(), initial[1]);
        for k in [b"c", b"d", b"e"] {
            assert_eq!(db.snapshot_get(1, k, cut).unwrap().value, None);
        }
        for reverse in [false, true] {
            assert!(matches!(
                db.snapshot_scan(1, Included(b"z"), Excluded(b"z"), reverse, 1, ts(19)),
                Err(Error::SnapshotTooOld { .. })
            ));
            for (at, mut rows) in [
                (cut, vec![live.clone(), initial[1].clone()]),
                (
                    next,
                    vec![initial[1].clone(), restored.clone(), new.clone()],
                ),
            ] {
                if reverse {
                    rows.reverse();
                }
                assert_eq!(
                    db.snapshot_scan(1, Unbounded, Unbounded, reverse, 10, at)
                        .unwrap(),
                    rows
                );
            }
        }
        assert_eq!(db.count(1).unwrap(), 3);
    };
    check(&db);
    db.compact_history().unwrap();
    check(&db);
    db.distributed_table(2).unwrap();
    let image = root.path().join("checkpoint");
    db.create_checkpoint(&image, prefix(4).position).unwrap();
    {
        let raw = Arc::new(
            RocksBlobs::inspect_rows(
                &image,
                sto_rocksdb::METADATA_COLUMN_FAMILY,
                BlockLayout::Default,
            )
            .unwrap(),
        );
        for name in ["default", "distributed-1", "distributed-2"] {
            assert_eq!(raw.history_low(name).unwrap(), Some(next.to_be_bytes()));
        }
        let mut physical = Vec::new();
        raw.snapshot()
            .unwrap()
            .scan_versions::<Error>("distributed-1", b"", None, |k, v, t| {
                physical.push((k.to_vec(), <[u8; 16]>::try_from(t).unwrap(), v[28]));
                Ok(true)
            })
            .unwrap();
        // No predecessor of a, no delete or predecessor of c or d. A marker
        // *above* the cutoff must remain. A bottommost live anchor keeps its
        // original HLC in the header even though the suffix has become zero.
        assert_eq!(
            physical,
            vec![
                (b"a".to_vec(), next.to_be_bytes(), 0),
                (b"a".to_vec(), [0; 16], 1),
                (b"b".to_vec(), [0; 16], 1),
                (b"d".to_vec(), next.to_be_bytes(), 1),
                (b"e".to_vec(), next.to_be_bytes(), 1),
            ]
        );
    }
    drop(db);
    let db = Database::open_distributed(&path, 7, true).unwrap();
    check(&db);
    let replica = Database::open_distributed(root.path().join("target"), 7, true).unwrap();
    replica
        .publish_checkpoint(&image, prefix(4).position)
        .unwrap();
    check(&replica);
    replica.apply_history(&prefix(5), next, &vec![]).unwrap();
    replica.compact_history().unwrap();
    assert_eq!(replica.snapshot_get(1, b"a", next).unwrap().value, None);
    assert_eq!(replica.snapshot_get(1, b"d", next).unwrap(), restored);
    assert!(matches!(
        replica.apply_history(&prefix(6), cut, &vec![]),
        Err(Error::Corruption(_))
    ));
    assert!(replica.is_fenced());
}

#[test]
fn a_replica_with_no_remaining_versions_is_not_a_fresh_database() {
    use mako_rocksdb_store::{BlockLayout, RocksBlobs};
    use std::sync::Arc;
    use sto_rocksdb::{recovery::Inspection, Placement, METADATA_COLUMN_FAMILY};

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    assert!(!db.has_rows().unwrap());
    db.complete_bootstrap().unwrap();
    db.apply_distributed(Some(&prefix(1)), &[row(b"k", Some(b"value"), 10)], &vec![])
        .unwrap();
    db.apply_distributed(Some(&prefix(2)), &[row(b"k", None, 20)], &vec![])
        .unwrap();
    db.apply_history(&prefix(3), ts(20), &vec![]).unwrap();
    db.compact_history().unwrap();
    assert_eq!(db.count(1).unwrap(), 0);
    assert!(db.distributed_page(1, None, 1).unwrap().0.is_empty());
    let image = root.path().join("image");
    db.create_checkpoint(&image, prefix(3).position).unwrap();
    let raw = Arc::new(
        RocksBlobs::inspect_rows(&image, METADATA_COLUMN_FAMILY, BlockLayout::Default).unwrap(),
    );
    assert!(!raw.has_rows(METADATA_COLUMN_FAMILY).unwrap());
    assert!(db.has_rows().unwrap());
    drop(db);
    let stopped = Inspection::open(&path, 7, true, &Placement::Local).unwrap();
    assert!(stopped.evidence.has_rows().unwrap());
}

#[test]
fn incomplete_import_cannot_advance_history_or_finish_creation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let digest = [7; 32];
    {
        let db = Database::open_distributed(&path, 7, true).unwrap();
        db.begin_import(digest).unwrap();
        db.bootstrap_distributed(&[row(b"k", Some(b"first page"), 10)])
            .unwrap();
    }
    let db = Database::open_distributed(&path, 7, true).unwrap();
    for cutoff in [MakoTimestamp::ZERO, ts(20)] {
        assert!(matches!(
            db.apply_history(&prefix(1), cutoff, &vec![]),
            Err(Error::InvalidState(_))
        ));
    }
    assert!(matches!(
        db.complete_bootstrap(),
        Err(Error::InvalidState(_))
    ));
    let partial = root.path().join("partial");
    assert!(matches!(
        db.checkpoint(&partial),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        db.create_checkpoint(&partial, Position::default()),
        Err(Error::InvalidState(_))
    ));
    assert!(!partial.exists());
    assert_eq!(db.history_mark(), (MakoTimestamp::ZERO, 0));
    assert_eq!(db.applied().unwrap(), Position::default());
    assert!(db.bootstrap_pending().unwrap());
    assert_eq!(db.pending_import().unwrap(), Some(digest));
    assert_eq!(
        db.distributed_page(1, None, 1).unwrap().0,
        [row(b"k", Some(b"first page"), 10)]
    );
    db.begin_import(digest).unwrap();
    db.finish_import(digest).unwrap();
    db.complete_bootstrap().unwrap();
    db.apply_history(&prefix(1), ts(20), &vec![]).unwrap();
    assert_eq!(db.history_mark(), (ts(20), 1));
}

#[test]
fn a_stopped_import_must_not_install_a_history_low_on_reopen() {
    use mako_rocksdb_store::{BlobOp, BlockLayout, Durability, RocksBlobs};
    use sto_rocksdb::{recovery::Inspection, Placement, METADATA_COLUMN_FAMILY};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.begin_import([7; 32]).unwrap();
    db.bootstrap_distributed(&[row(b"k", Some(b"first page"), 10)])
        .unwrap();
    drop(db);
    let raw = || {
        RocksBlobs::open_rows(
            &path,
            METADATA_COLUMN_FAMILY,
            Durability::Sync,
            BlockLayout::Default,
            false,
        )
        .unwrap()
    };
    // Even a syntactically valid mark covered by the seed's clock is
    // impossible while the source is still being copied.
    let mut mark = ts(10).to_be_bytes().to_vec();
    mark.extend_from_slice(&1u64.to_be_bytes());
    raw()
        .write_versioned(
            &[],
            METADATA_COLUMN_FAMILY,
            &[BlobOp::Put {
                key: &[0, 16],
                val: &mark,
            }],
        )
        .unwrap();
    assert!(matches!(
        Database::open_distributed(&path, 7, true),
        Err(Error::Corruption(_))
    ));
    assert!(matches!(
        Inspection::open(&path, 7, true, &Placement::Local),
        Err(Error::Corruption(_))
    ));
    let storage = raw();
    assert_eq!(storage.history_low("distributed-1").unwrap(), None);
}

#[test]
fn a_sealed_empty_replica_cannot_start_a_seed_page() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("db"), 7, true).unwrap();
    db.complete_bootstrap().unwrap();
    assert!(matches!(
        db.begin_import([7; 32]),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        db.bootstrap_distributed(&[row(b"k", Some(b"late"), 10)]),
        Err(Error::InvalidCommand(_))
    ));
    assert!(!db.has_rows().unwrap());
    assert_eq!(db.pending_import().unwrap(), None);
}

#[test]
fn a_checkpoint_with_an_import_in_progress_cannot_be_served() {
    use mako_rocksdb_store::{BlobOp, BlockLayout, Durability, RocksBlobs};
    use sto_rocksdb::{recovery::Evidence, METADATA_COLUMN_FAMILY};

    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("source"), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.complete_bootstrap().unwrap();
    db.apply_distributed(Some(&prefix(1)), &[row(b"k", Some(b"v"), 10)], &vec![])
        .unwrap();
    let image = root.path().join("image");
    let position = prefix(1).position;
    db.create_checkpoint(&image, position).unwrap();
    {
        let raw = RocksBlobs::open_rows(
            &image,
            METADATA_COLUMN_FAMILY,
            Durability::Sync,
            BlockLayout::Default,
            false,
        )
        .unwrap();
        raw.write_versioned(
            &[],
            METADATA_COLUMN_FAMILY,
            &[BlobOp::Put {
                key: &[0, 15],
                val: &[7; 32],
            }],
        )
        .unwrap();
    }
    // Check the stopped, same-position, and advancing paths independently.
    assert!(matches!(
        Evidence::checkpoint(&image, 7, true, position, true),
        Err(Error::Corruption(_))
    ));
    assert!(matches!(
        db.validate_checkpoint(&image, position),
        Err(Error::Corruption(_))
    ));
    let replica = Database::open_distributed(root.path().join("target"), 7, true).unwrap();
    assert!(matches!(
        replica.publish_checkpoint(&image, position),
        Err(Error::Corruption(_))
    ));
    assert_eq!(replica.applied().unwrap(), Position::default());
}

#[test]
fn a_removed_marker_still_excludes_an_older_or_equal_first_vote() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("db"), 7, false).unwrap();
    db.distributed_table(1).unwrap();
    db.apply_distributed(Some(&prefix(1)), &[row(b"k", Some(b"old"), 10)], &vec![])
        .unwrap();
    db.apply_distributed(Some(&prefix(2)), &[row(b"k", None, 20)], &vec![])
        .unwrap();
    db.apply_history(&prefix(3), ts(20), &vec![]).unwrap();
    db.compact_history().unwrap();
    let mut worker = db.attach_worker().unwrap();
    for n in [12, 20, 21] {
        let new = row(b"k", Some(b"new"), n);
        if n <= 20 {
            assert!(matches!(
                db.apply_distributed(None, std::slice::from_ref(&new), &vec![]),
                Err(Error::StaleCommitTime)
            ));
        }
        let mut tx = worker.begin().unwrap();
        tx.put(1, b"k", b"new").unwrap();
        let mut prepared = tx
            .prepare(sto_rocksdb::RequestId {
                client: 1,
                sequence: n.into(),
            })
            .unwrap();
        prepared.certify().unwrap();
        if n <= 20 {
            assert!(matches!(
                prepared.admit_distributed(new.commit_time),
                Err(Error::StaleCommitTime)
            ));
        } else {
            prepared.admit_distributed(new.commit_time).unwrap();
            prepared.install_distributed(new.commit_time).unwrap();
        }
    }
    assert_eq!(
        db.snapshot_get(1, b"k", ts(21)).unwrap().value,
        Some(b"new".to_vec())
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn recovery_reconciles_a_partly_applied_manifest_but_refuses_a_low_ahead() {
    use mako_rocksdb_store::{BlockLayout, Durability, RocksBlobs};
    use sto_rocksdb::{recovery::Inspection, ApplyFault, Placement, METADATA_COLUMN_FAMILY};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let original = row(b"k", Some(b"v"), 10);
    db.apply_distributed(Some(&prefix(1)), std::slice::from_ref(&original), &vec![])
        .unwrap();
    db.inject_apply_fault(ApplyFault::AfterBatch);
    assert!(matches!(
        db.apply_history(&prefix(2), ts(20), &vec![]),
        Err(Error::Storage(_))
    ));
    assert!(db.is_fenced());
    drop(db);
    let raw = || {
        RocksBlobs::open_rows(
            &path,
            METADATA_COLUMN_FAMILY,
            Durability::Sync,
            BlockLayout::Default,
            false,
        )
        .unwrap()
    };
    let target = ts(20).with_origin(8).unwrap().to_be_bytes();
    {
        let r = raw();
        assert_eq!(r.history_low("default").unwrap(), None);
        assert_eq!(r.history_low("distributed-1").unwrap(), None);
        r.advance_history("default", target).unwrap();
    }
    let inspection = Inspection::open(&path, 7, true, &Placement::Local).unwrap();
    assert_eq!(inspection.evidence.history_cutoff(), ts(20));
    drop(inspection);
    let db = Database::open_distributed(&path, 7, true).unwrap();
    assert_eq!(db.history_cutoff(), ts(20));
    assert_eq!(db.snapshot_get(1, b"k", ts(20)).unwrap(), original);
    assert!(matches!(
        db.snapshot_get(1, b"k", ts(19)),
        Err(Error::SnapshotTooOld { .. })
    ));
    drop(db);
    {
        let r = raw();
        assert_eq!(r.history_low("default").unwrap(), Some(target));
        assert_eq!(r.history_low("distributed-1").unwrap(), Some(target));
        r.advance_history("distributed-1", ts(30).to_be_bytes())
            .unwrap();
    }
    assert!(
        matches!(Inspection::open(&path, 7, true, &Placement::Local),
        Err(Error::Corruption(s)) if s.contains("history low ahead"))
    );
    assert!(matches!(Database::open_distributed(&path, 7, true),
        Err(Error::Corruption(s)) if s.contains("history low ahead")));
}

#[test]
fn raw_retries_verify_the_surviving_anchor_and_do_not_install_retired_effects() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("db"), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    for n in 1..=3 {
        let value = [n];
        db.apply_distributed(
            Some(&prefix(n.into())),
            &[row(b"k", Some(&value), 10 * u32::from(n))],
            &vec![],
        )
        .unwrap();
    }
    db.apply_history(&prefix(4), ts(20), &vec![]).unwrap();
    db.compact_history().unwrap();
    let retained = row(b"k", Some(&[2]), 20);
    for p in [None, Some(&prefix(2))] {
        db.apply_distributed(p, std::slice::from_ref(&retained), &vec![])
            .unwrap();
    }
    assert!(matches!(
        db.apply_distributed(Some(&prefix(1)), &[row(b"k", Some(&[1]), 10)], &vec![]),
        Err(Error::SnapshotTooOld { .. })
    ));
    assert!(!db.is_fenced());
    assert_eq!(db.snapshot_get(1, b"k", ts(20)).unwrap(), retained);
    assert_eq!(
        db.snapshot_get(1, b"k", ts(30)).unwrap().value,
        Some(vec![3])
    );
    assert!(matches!(
        db.apply_distributed(None, &[row(b"k", Some(b"conflict"), 20)], &vec![]),
        Err(Error::Corruption(_))
    ));
    assert!(db.is_fenced());
}

#[test]
fn rolling_cutoffs_match_the_unpruned_model_across_key_prefixes_and_timestamp_carries() {
    use mako_rocksdb_store::{BlockLayout, RocksBlobs};
    use std::{collections::BTreeMap, sync::Arc};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let mut db = Database::open_distributed(&path, 7, true).unwrap();
    let keys: &[&[u8]] = &[
        b"",
        b"\0",
        b"\0\xff",
        b"a",
        b"a\0",
        b"a\0\0",
        b"b",
        b"\xff",
        b"\xff\xff",
    ];
    let mut model = BTreeMap::new();
    let source = [1; 32];
    db.begin_import(source).unwrap();
    for &key in keys {
        let mut seed = row(key, Some(b"seed"), 0);
        seed.commit_time = CommitTime::default();
        db.bootstrap_distributed(std::slice::from_ref(&seed))
            .unwrap();
        model.insert(key, vec![seed]);
    }
    db.finish_import(source).unwrap();
    db.complete_bootstrap().unwrap();
    let mut index = 0;
    for round in 1..=5 {
        let tick = |logical, origin| MakoTimestamp::new(1000 + round, logical, origin).unwrap();
        let times = [
            tick(0, 1),
            tick(0, 2),
            tick(0, u32::MAX),
            tick(1, 1),
            tick(u32::MAX, u32::MAX),
        ];
        let cut = times[[0, 2, 4, 0, 4][round as usize - 1]];
        for (n, at) in times.into_iter().enumerate() {
            let mut changes = vec![];
            for (i, (&key, versions)) in model.iter_mut().enumerate() {
                let slot = (i + 3 * n + round as usize) % 6;
                if slot <= 1 || key == b"b" {
                    continue;
                }
                let payload = [round as u8, n as u8, i as u8];
                let mut new = row(key, (slot > 3).then_some(payload.as_slice()), 1);
                new.commit_time = CommitTime::new(at, DistributedTerm::new(11 + n as u32).unwrap());
                versions.push(new.clone());
                changes.push(new);
            }
            index += 1;
            db.apply_distributed(Some(&prefix(index)), &changes, &vec![])
                .unwrap();
            if n % 2 == 0 {
                db.flush(true).unwrap();
            }
        }
        let usage = db.disk_usage(1).unwrap();
        index += 1;
        db.apply_history(&prefix(index), cut, &vec![]).unwrap();
        let check = |db: &Database| {
            assert_eq!(db.history_cutoff(), cut);
            for at in times.into_iter().filter(|t| *t >= cut) {
                let mut live = vec![];
                for (&key, versions) in &model {
                    let found = versions
                        .iter()
                        .rev()
                        .find(|r| r.commit_time.timestamp() <= at)
                        .unwrap();
                    let actual = db.snapshot_get(1, key, at).unwrap();
                    if found.value.is_none() && found.commit_time.timestamp() <= cut {
                        assert_eq!(actual.value, None);
                        assert!(actual.commit_time.is_zero());
                    } else {
                        assert_eq!(&actual, found);
                    }
                    if found.value.is_some() {
                        live.push(found.clone());
                    }
                }
                if at == times[4] {
                    assert_eq!(db.count(1).unwrap(), live.len() as u64);
                }
                for reverse in [false, true] {
                    if reverse {
                        live.reverse();
                    }
                    assert_eq!(
                        db.snapshot_scan(1, Unbounded, Unbounded, reverse, 20, at)
                            .unwrap(),
                        live
                    );
                    let bounded = live
                        .iter()
                        .filter(|r| r.key.as_slice() > b"a" && r.key.as_slice() <= b"\xff")
                        .take(2)
                        .cloned()
                        .collect::<Vec<_>>();
                    assert_eq!(
                        db.snapshot_scan(1, Excluded(b"a"), Included(b"\xff"), reverse, 2, at)
                            .unwrap(),
                        bounded
                    );
                }
            }
        };
        check(&db);
        usage.compact_range(b"", b"\xff\xff\0").unwrap();
        usage.reclaimable(b"", b"\xff\xff\0", || true).unwrap();
        drop(usage);
        check(&db);
        db.compact_history().unwrap();
        check(&db);
        let image = root.path().join(format!("round-{round}"));
        db.create_checkpoint(&image, prefix(index).position)
            .unwrap();
        let raw = Arc::new(
            RocksBlobs::inspect_rows(
                &image,
                sto_rocksdb::METADATA_COLUMN_FAMILY,
                BlockLayout::Default,
            )
            .unwrap(),
        );
        let mut entries = vec![];
        raw.snapshot()
            .unwrap()
            .scan_versions::<Error>("distributed-1", b"", None, |k, v, t| {
                entries.push((k.to_vec(), v[..20].to_vec(), t.to_vec(), v[28]));
                Ok(true)
            })
            .unwrap();
        let mut expected = vec![];
        for (&key, versions) in &model {
            for r in versions.iter().rev() {
                let at = r.commit_time.timestamp();
                if at > cut || r.value.is_some() {
                    let suffix = if at > cut { at } else { MakoTimestamp::ZERO };
                    expected.push((
                        key.to_vec(),
                        r.commit_time.to_be_bytes().to_vec(),
                        suffix.to_be_bytes().to_vec(),
                        u8::from(r.value.is_some()),
                    ));
                }
                if at <= cut {
                    break;
                }
            }
        }
        assert_eq!(entries, expected, "round {round}");
        drop(db);
        db = Database::open_distributed(&path, 7, true).unwrap();
        check(&db);
    }
}

#[test]
fn a_sequence_lease_cannot_resurrect_a_deleted_row_or_validate_a_reused_generation() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("db"), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let apply = |i, v, n| {
        db.apply_distributed(Some(&prefix(i)), &[row(b"k", v, n)], &vec![])
            .unwrap();
        db.flush(true).unwrap();
    };
    apply(1, Some(b"old".as_slice()), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut stale = worker.begin().unwrap();
    assert_eq!(stale.get(1, b"k").unwrap(), Some(b"old".to_vec()));
    stale.put(1, b"k", b"stale update").unwrap();
    apply(2, None, 20);
    db.apply_history(&prefix(3), ts(20), &vec![]).unwrap();
    let deleted = || {
        let row = db.snapshot_get(1, b"k", ts(20)).unwrap();
        assert!(row.commit_time.is_zero());
        assert_eq!(row.value, None);
        for reverse in [false, true] {
            assert!(db
                .snapshot_scan(1, Unbounded, Unbounded, reverse, 1, ts(20))
                .unwrap()
                .is_empty());
        }
    };
    db.compact_history().unwrap();
    deleted();
    // Both "old" and "new" now have generation one. The old epoch must
    // prevent the stale update even with a perfectly fresh commit time.
    apply(4, Some(b"new".as_slice()), 30);
    db.compact_history().unwrap();
    deleted();
    let vote = stale
        .prepare(sto_rocksdb::RequestId {
            client: 11,
            sequence: 99,
        })
        .and_then(|mut prepared| {
            prepared.certify()?;
            prepared.admit_distributed(CommitTime::new(ts(40), Default::default()))
        });
    assert!(matches!(vote, Err(Error::Conflict)), "{vote:?}");
    db.compact_history().unwrap();
    deleted();
    assert_eq!(
        db.snapshot_get(1, b"k", ts(40)).unwrap(),
        row(b"k", Some(b"new"), 30)
    );
    assert_eq!(db.count(1).unwrap(), 1);
    assert!(!db.is_fenced());
}
