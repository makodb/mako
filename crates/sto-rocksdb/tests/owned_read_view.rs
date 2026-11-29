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
fn put(db: &Database, key: &[u8], value: Option<&[u8]>, time_term: u32) {
    db.apply_distributed(
        None,
        &[Row {
            table: 1,
            key: key.to_vec(),
            value: value.map(Vec::from),
            time_term,
        }],
        &Vec::new(),
    )
    .unwrap();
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
                assert_eq!(row.time_term, 10);
                let deleted = view.get(1, b"deleted").unwrap();
                assert_eq!(deleted.value, None);
                assert_eq!(deleted.time_term, 20);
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
                    time_term: 10,
                },
                Row {
                    table: 1,
                    key: b"two".to_vec(),
                    value: Some(b"new".to_vec()),
                    time_term: 10,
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
