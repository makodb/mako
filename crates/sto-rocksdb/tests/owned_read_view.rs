use std::{ops::Bound::*, sync::Arc};
use sto_rocksdb::{
    distributed::Row, Database, Error, MAX_COMMAND_BYTES, MAX_KEY_BYTES, MAX_OWNED_READ_VIEWS,
    MAX_READ_VIEW_ROWS,
};

fn fixture() -> (std::path::PathBuf, Arc<Database>) {
    let path = tempfile::tempdir().unwrap().keep();
    eprintln!("owned read-view fixture: {}", path.display());
    let db = Database::open_distributed(&path, 7, true).unwrap();
    db.distributed_table(1).unwrap();
    (path, db)
}
fn put(db: &Database, key: &[u8], value: Option<&[u8]>, physical: u64) {
    db.apply_distributed(
        None,
        &[Row {
            table: 1,
            key: key.to_vec(),
            value: value.map(Vec::from),
            commit_time: commit(physical),
        }],
        &Vec::new(),
    )
    .unwrap();
}

#[test]
fn independent_captures_share_export_budget_and_never_replace_an_active_base() {
    let (path, db) = fixture();
    put(&db, b"key", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let original = tx.export_read_view().unwrap();
    put(&db, b"key", Some(b"new"), 20);
    let mut views = Vec::new();
    for _ in 1..MAX_OWNED_READ_VIEWS {
        views.push(db.capture_read_view().unwrap());
    }
    assert!(matches!(db.capture_read_view(), Err(Error::TooLarge)));
    let clone = views.last().unwrap().clone();
    drop(views.pop());
    assert!(matches!(db.capture_read_view(), Err(Error::TooLarge)));
    drop(clone);
    let latest = db.capture_read_view().unwrap();
    assert_eq!(
        latest.get(1, b"key").unwrap().value.as_deref(),
        Some(b"new".as_slice())
    );
    assert_eq!(
        original.get(1, b"key").unwrap().value.as_deref(),
        Some(b"old".as_slice())
    );
    assert_eq!(
        tx.get(1, b"key").unwrap().as_deref(),
        Some(b"old".as_slice())
    );
    assert!(Arc::ptr_eq(&original, &tx.export_read_view().unwrap()));
    tx.rollback();
    drop(original);
    drop(latest);
    drop(views);
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn exports_are_bounded_and_last_owner_releases_the_reservation() {
    let (path, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut views = Vec::new();
    for _ in 0..MAX_OWNED_READ_VIEWS {
        let mut tx = worker.begin().unwrap();
        let view = tx.export_read_view().unwrap();
        assert!(Arc::ptr_eq(&view, &tx.export_read_view().unwrap()));
        tx.rollback();
        views.push(view);
    }
    let last = Arc::clone(views.last().unwrap());
    let mut tx = worker.begin().unwrap();
    assert!(matches!(tx.export_read_view(), Err(Error::TooLarge)));
    drop(views.pop());
    assert!(
        matches!(tx.export_read_view(), Err(Error::TooLarge)),
        "a clone still owns the reservation"
    );
    assert_eq!(
        tx.get(1, b"absent").unwrap(),
        None,
        "capacity does not poison the participant"
    );
    drop(last);
    let recovered = tx.export_read_view().unwrap();
    tx.rollback();
    drop(recovered);
    drop(views);
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn owned_snapshot_keeps_root_and_rows_after_worker_and_database_handles_drop() {
    let (path, db) = fixture();
    put(&db, b"key", Some(b"before"), 10);
    put(&db, b"deleted", None, 20);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.rollback();
    drop(worker);
    put(&db, b"key", Some(b"after"), 30);
    put(&db, b"deleted", Some(b"new"), 40);
    let weak = Arc::downgrade(&db);
    drop(db);
    assert!(weak.upgrade().is_some());
    assert!(
        Database::open_distributed(&path, 7, true).is_err(),
        "the root remains owned"
    );
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let row = view.get(1, b"key").unwrap();
                assert_eq!(row.value.as_deref(), Some(b"before".as_slice()));
                assert_eq!(row.commit_time, commit(10));
                let deleted = view.get(1, b"deleted").unwrap();
                assert_eq!(deleted.value, None);
                assert_eq!(deleted.commit_time, commit(20));
                assert_eq!(
                    view.scan(1, Unbounded, Unbounded, false, 8).unwrap(),
                    vec![row]
                );
            });
        }
    });
    drop(view);
    assert!(weak.upgrade().is_none());
    drop(Database::open_distributed(&path, 7, true).unwrap());
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn bounds_budgets_and_fencing_do_not_refresh_or_poison_an_owned_view() {
    let (path, db) = fixture();
    for key in [b"".as_slice(), b"a", b"a\0", b"b", b"z"] {
        put(&db, key, Some(key), 10);
    }
    let maximum_key = vec![b'x'; MAX_KEY_BYTES];
    put(&db, &maximum_key, Some(b"maximum key"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.rollback();
    for reverse in [false, true] {
        let rows = view
            .scan(1, Excluded(b"a"), Included(b"b"), reverse, 8)
            .unwrap();
        let mut expected = vec![b"a\0".to_vec(), b"b".to_vec()];
        if reverse {
            expected.reverse();
        }
        assert_eq!(
            rows.into_iter().map(|r| r.key).collect::<Vec<_>>(),
            expected
        );
        assert!(view
            .scan(1, Included(b"z"), Excluded(b"a"), reverse, 8)
            .unwrap()
            .is_empty());
        assert!(view
            .scan(1, Unbounded, Unbounded, reverse, 0)
            .unwrap()
            .is_empty());
        assert_eq!(
            view.scan(
                1,
                Included(&maximum_key),
                Included(&maximum_key),
                reverse,
                1
            )
            .unwrap()
            .len(),
            1
        );
        assert!(view
            .scan(
                1,
                Excluded(&maximum_key),
                Included(&maximum_key),
                reverse,
                1
            )
            .unwrap()
            .is_empty());
    }
    assert!(matches!(
        view.scan(1, Unbounded, Unbounded, false, MAX_READ_VIEW_ROWS + 1),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        view.get(1, &vec![0; MAX_KEY_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    assert!(matches!(view.get(2, b""), Err(Error::UnknownTable(2))));
    db.distributed_table(2).unwrap();
    assert!(
        matches!(view.get(2, b""), Err(Error::UnknownTable(2))),
        "the catalog is captured too"
    );
    assert_eq!(view.get(1, b"b").unwrap().value, Some(b"b".to_vec()));
    db.fence();
    assert!(matches!(view.get(1, b"b"), Err(Error::Fenced)));
    assert!(matches!(
        view.scan(1, Unbounded, Unbounded, false, 0),
        Err(Error::Fenced)
    ));
    drop(view);
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn scan_byte_budget_returns_an_error_without_consuming_the_view() {
    let (path, db) = fixture();
    let value = vec![17; MAX_COMMAND_BYTES / 2];
    put(&db, b"a", Some(&value), 10);
    put(&db, b"b", Some(&value), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.rollback();
    assert!(matches!(
        view.scan(1, Unbounded, Unbounded, false, 2),
        Err(Error::TooLarge)
    ));
    let first = view.scan(1, Unbounded, Unbounded, false, 1).unwrap();
    let second = view
        .scan(1, Excluded(&first[0].key), Unbounded, false, 1)
        .unwrap();
    assert_eq!(first[0].key, b"a");
    assert_eq!(second[0].key, b"b");
    assert_eq!(second[0].value.as_deref(), Some(value.as_slice()));
    drop(view);
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn owned_view_rejects_storage_replacement_even_when_mutation_generation_decreases() {
    let (path, db) = fixture();
    for time in [10, 20, 30, 40] {
        put(&db, b"original", Some(b"old"), time);
    }
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let view = tx.export_read_view().unwrap();
    let before = view.captured_generation();
    tx.rollback();
    drop(worker);

    let donor_path = tempfile::tempdir().unwrap().keep();
    eprintln!("publication replacement donor: {}", donor_path.display());
    let donor = Database::open_distributed(donor_path.join("db"), 7, true).unwrap();
    donor.distributed_table(1).unwrap();
    let position = sto_rocksdb::Position { index: 1, term: 1 };
    donor
        .apply_distributed(
            Some(&sto_rocksdb::distributed::Prefix {
                position,
                fingerprint: [71; 32],
            }),
            &[
                Row {
                    table: 1,
                    key: b"one".to_vec(),
                    value: Some(b"new".to_vec()),
                    commit_time: commit(10),
                },
                Row {
                    table: 1,
                    key: b"two".to_vec(),
                    value: Some(b"new".to_vec()),
                    commit_time: commit(10),
                },
            ],
            &Vec::new(),
        )
        .unwrap();
    let checkpoint = donor_path.join("checkpoint");
    donor.create_checkpoint(&checkpoint, position).unwrap();
    db.publish_checkpoint(&checkpoint, position).unwrap();
    assert!(matches!(view.check_lifetime(), Err(Error::Conflict)));
    assert!(matches!(view.get(1, b"original"), Err(Error::Conflict)));
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert!(tx.read_view_facts().unwrap().captured_generation < before);
    assert_eq!(tx.get(1, b"one").unwrap(), Some(b"new".to_vec()));
    assert_eq!(tx.get(1, b"original").unwrap(), None);
    tx.rollback();
    drop(worker);
    drop(view);
    drop(db);
    drop(donor);
    std::fs::remove_dir_all(path).unwrap();
    std::fs::remove_dir_all(donor_path).unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn owned_view_facts_observe_pending_and_finishing_writers_without_refreshing() {
    for pending_before_sample in [false, true] {
        let (path, db) = fixture();
        put(&db, b"a", Some(b"old-a"), 10);
        put(&db, b"b", Some(b"old-b"), 10);
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        let view = tx.export_read_view().unwrap();
        tx.rollback();
        let before = view.read_view_facts().unwrap();
        assert_eq!(before.captured_generation, before.current_generation);
        assert_eq!(before.captured_epoch, before.current_epoch);
        assert_eq!(before.writers, 0);
        let publish = |mut prepared: sto_rocksdb::Prepared<'_>| {
            db.apply_distributed(
                None,
                &[
                    Row {
                        table: 1,
                        key: b"a".to_vec(),
                        value: Some(b"new-a".to_vec()),
                        commit_time: commit(20),
                    },
                    Row {
                        table: 1,
                        key: b"b".to_vec(),
                        value: Some(b"new-b".to_vec()),
                        commit_time: commit(20),
                    },
                ],
                &Vec::new(),
            )
            .unwrap();
            prepared.complete_distributed(commit(20)).unwrap();
        };
        let after = if pending_before_sample {
            let prepared = prepare_view_publication(&mut worker);
            let pending = view.read_view_facts().unwrap();
            assert!(pending.writers > 0);
            assert_eq!(pending.current_generation, before.current_generation);
            view.read_view_facts_after_reservations(|| publish(prepared))
                .unwrap()
        } else {
            view.read_view_facts_after_reservations(|| {
                publish(prepare_view_publication(&mut worker));
            })
            .unwrap()
        };
        assert_eq!(after.writers > 0, pending_before_sample);
        assert_eq!(after.captured_generation, before.captured_generation);
        assert_eq!(after.current_generation, before.current_generation + 2);
        assert_eq!(view.read_view_facts().unwrap().writers, 0);
        assert_eq!(view.get(1, b"a").unwrap().value, Some(b"old-a".to_vec()));
        db.fence();
        assert!(matches!(view.read_view_facts(), Err(Error::Fenced)));
        drop(worker);
        drop(view);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[cfg(feature = "test-hooks")]
fn prepare_view_publication(worker: &mut sto_rocksdb::Worker) -> sto_rocksdb::Prepared<'_> {
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a", b"new-a").unwrap();
    tx.put(1, b"b", b"new-b").unwrap();
    let mut prepared = tx
        .prepare(sto_rocksdb::RequestId {
            client: 8,
            sequence: 1,
        })
        .unwrap();
    prepared.certify().unwrap();
    prepared
}

fn commit(physical: u64) -> sto_core::clock::distributed::CommitTime {
    sto_core::clock::distributed::CommitTime::new(
        sto_core::clock::MakoTimestamp::new((1 << 48) + physical, 123, 1).unwrap(),
        sto_core::clock::distributed::DistributedTerm::new(12345).unwrap(),
    )
}

#[test]
fn transaction_scans_accept_successor_bounds_for_maximum_keys() {
    let (path, db) = fixture();
    let a = vec![0; MAX_KEY_BYTES];
    let mut b = a.clone();
    *b.last_mut().unwrap() = 1;
    put(&db, &a, Some(b"a"), 10);
    put(&db, &b, Some(b"b"), 20);
    let mut after_a = a.clone();
    after_a.push(0);
    let mut after_b = b.clone();
    after_b.push(0);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let expected = vec![(a.clone(), b"a".to_vec()), (b.clone(), b"b".to_vec())];
    assert_eq!(tx.scan(1, &a, Some(&after_b), 8).unwrap(), expected);
    assert_eq!(
        tx.reverse_scan(1, &a, Some(&after_b), 8).unwrap(),
        expected.into_iter().rev().collect::<Vec<_>>()
    );
    assert_eq!(
        tx.scan(1, &after_a, Some(&after_b), 8).unwrap(),
        vec![(b, b"b".to_vec())]
    );
    assert!(tx.scan(1, &after_b, None, 8).unwrap().is_empty());
    tx.rollback();
    for (start, end) in [
        (vec![0; MAX_KEY_BYTES + 2], None),
        (Vec::new(), Some(vec![0; MAX_KEY_BYTES + 2])),
    ] {
        let mut tx = worker.begin().unwrap();
        assert!(matches!(
            tx.scan(1, &start, end.as_deref(), 8),
            Err(Error::TooLarge)
        ));
        tx.rollback();
    }
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}
