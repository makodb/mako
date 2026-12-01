use std::{ops::Bound::*, sync::Arc};
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_rocksdb::{distributed::Row, Database, Error, MAX_OWNED_READ_VIEWS};

fn fixture() -> (tempfile::TempDir, Arc<Database>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path().join("db"), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.distributed_table(2).unwrap();
    (dir, db)
}
fn time(physical: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + physical, 123, 1).unwrap(),
        DistributedTerm::new(1).unwrap(),
    )
}
fn row(table: u64, key: &[u8], value: Option<&[u8]>, physical: u64) -> Row {
    Row {
        table,
        key: key.to_vec(),
        value: value.map(Vec::from),
        commit_time: time(physical),
    }
}
fn put(db: &Database, table: u64, key: &[u8], value: Option<&[u8]>, physical: u64) {
    db.apply_distributed(None, &[row(table, key, value, physical)], &vec![])
        .unwrap();
}

#[test]
fn catalog_views_keep_independent_bases_and_scope_publication_facts() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    put(&db, 1, b"a/deleted", None, 10);
    let old = db.capture_catalog_read_view(1, b"a/").unwrap();
    let other = db.capture_catalog_read_view(1, b"b/").unwrap();
    let table2 = db.capture_catalog_read_view(2, b"a/").unwrap();
    assert!(old.belongs_to(&db));
    assert_eq!(old.table(), 1);
    assert_eq!(old.prefix(), b"a/");
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/key", b"private").unwrap();
    let private = db.capture_catalog_read_view(1, b"a/").unwrap();
    assert_eq!(private.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
    assert_eq!(tx.get(1, b"a/key").unwrap(), Some(b"private".to_vec()));
    put(&db, 1, b"a/key", Some(b"new"), 20);
    put(&db, 1, b"a/deleted", Some(b"restored"), 30);
    let fresh = db.capture_catalog_read_view(1, b"a/").unwrap();
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(fresh.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
    assert!(table2.catalog_facts().unwrap().is_current());
    let facts = other.read_view_facts().unwrap();
    assert!(facts.current_generation > facts.captured_generation);
    assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
    assert_eq!(old.get(b"a/deleted").unwrap().commit_time, time(10));
    assert_eq!(old.get(b"a/deleted").unwrap().value, None);
    assert_eq!(fresh.get(b"a/key").unwrap().value, Some(b"new".to_vec()));
    assert_eq!(tx.get(1, b"a/key").unwrap(), Some(b"private".to_vec()));
    tx.rollback();
    drop(worker);
    drop(db);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
                assert!(fresh.catalog_facts().unwrap().is_current());
            });
        }
    });
}

#[test]
fn catalog_view_reads_enforce_binary_prefix_bounds_and_native_limits() {
    let (_dir, db) = fixture();
    for key in [
        b"a\xff".as_slice(),
        b"a\xff\0",
        b"a\xffz",
        b"b",
        b"\xff",
        b"\xff\xff",
    ] {
        put(&db, 1, key, Some(key), 10);
    }
    let view = db.capture_catalog_read_view(1, b"a\xff").unwrap();
    for reverse in [false, true] {
        let rows = view
            .scan(Included(b"a\xff"), Excluded(b"b"), reverse, 8)
            .unwrap();
        let mut expected = vec![b"a\xff".to_vec(), b"a\xff\0".to_vec(), b"a\xffz".to_vec()];
        if reverse {
            expected.reverse();
        }
        assert_eq!(
            rows.into_iter().map(|r| r.key).collect::<Vec<_>>(),
            expected
        );
        assert!(view
            .scan(Included(b"a\xffz"), Excluded(b"a\xff"), reverse, 8)
            .unwrap()
            .is_empty());
        assert!(view
            .scan(Included(b"a\xff"), Excluded(b"b"), reverse, 0)
            .unwrap()
            .is_empty());
        for (lower, upper) in [
            (Unbounded, Excluded(b"b".as_slice())),
            (Included(b"a\xff".as_slice()), Included(b"b".as_slice())),
            (Included(b"a\xff".as_slice()), Unbounded),
            (Excluded(b"b".as_slice()), Excluded(b"b".as_slice())),
        ] {
            for limit in [0, 8] {
                assert!(matches!(
                    view.scan(lower, upper, reverse, limit),
                    Err(Error::InvalidState(_))
                ));
            }
        }
    }
    assert!(matches!(view.get(b"b"), Err(Error::InvalidState(_))));
    let mut long = b"a\xff".to_vec();
    long.resize(sto_rocksdb::MAX_KEY_BYTES + 1, 0);
    assert!(matches!(view.get(&long), Err(Error::TooLarge)));
    assert!(matches!(
        view.scan(Included(b"a\xff"), Excluded(b"b"), false, 4097),
        Err(Error::TooLarge)
    ));
    let high = db.capture_catalog_read_view(1, b"\xff").unwrap();
    assert_eq!(
        high.scan(Included(b"\xff"), Unbounded, true, 8)
            .unwrap()
            .len(),
        2
    );
    let all = db.capture_catalog_read_view(1, b"").unwrap();
    assert_eq!(all.scan(Unbounded, Unbounded, false, 8).unwrap().len(), 6);
    db.fence();
    assert!(matches!(view.get(b"a\xff"), Err(Error::Fenced)));
    assert!(matches!(
        view.scan(Included(b"a\xff"), Excluded(b"b"), false, 0),
        Err(Error::Fenced)
    ));
    assert!(matches!(view.catalog_facts(), Err(Error::Fenced)));
}

#[test]
fn failed_catalog_captures_release_both_budgets_and_clones_share_reservations() {
    let (_dir, db) = fixture();
    let mut physical: Vec<_> = (0..MAX_OWNED_READ_VIEWS)
        .map(|_| db.capture_read_view().unwrap())
        .collect();
    for _ in 0..256 {
        assert!(matches!(
            db.capture_catalog_read_view(1, b"a/"),
            Err(Error::TooLarge)
        ));
    }
    drop(physical.pop());
    let view = db.capture_catalog_read_view(1, b"a/").unwrap();
    let copy = view.clone();
    drop(view);
    assert!(matches!(db.capture_read_view(), Err(Error::TooLarge)));
    assert_eq!(copy.get(b"a/missing").unwrap().value, None);
    drop(copy);
    drop(physical);
    let pins: Vec<_> = (0..sto_core::catalog::MAX_PINS)
        .map(|_| db.capture_catalog_pin(1, b"a/").unwrap())
        .collect();
    for _ in 0..256 {
        assert!(matches!(
            db.capture_catalog_read_view(1, b"a/"),
            Err(Error::TooLarge)
        ));
    }
    drop(pins);
    let views: Vec<_> = (0..MAX_OWNED_READ_VIEWS)
        .map(|_| db.capture_catalog_read_view(1, b"a/").unwrap())
        .collect();
    assert!(views
        .iter()
        .all(|v| v.catalog_facts().unwrap().is_current()));
}

#[test]
fn catalog_views_reject_checkpoint_replacement_and_unknown_tables() {
    let (dir, db) = fixture();
    let (_donor_dir, donor) = fixture();
    assert!(matches!(
        db.capture_catalog_read_view(99, b"a/"),
        Err(Error::UnknownTable(99))
    ));
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let old = db.capture_catalog_read_view(1, b"a/").unwrap();
    assert!(!old.belongs_to(&donor));
    let position = sto_rocksdb::Position { index: 1, term: 1 };
    donor
        .apply_distributed(
            Some(&sto_rocksdb::distributed::Prefix {
                position,
                fingerprint: [1; 32],
            }),
            &[row(1, b"a/key", Some(b"replacement"), 20)],
            &vec![],
        )
        .unwrap();
    let checkpoint = dir.path().join("checkpoint");
    donor.create_checkpoint(&checkpoint, position).unwrap();
    db.publish_checkpoint(&checkpoint, position).unwrap();
    assert!(matches!(old.get(b"a/key"), Err(Error::Conflict)));
    assert!(matches!(old.catalog_facts(), Err(Error::Conflict)));
    assert!(matches!(old.read_view_facts(), Err(Error::Conflict)));
    assert!(matches!(
        old.scan(Included(b"a/"), Excluded(b"a0"), false, 0),
        Err(Error::Conflict)
    ));
    let new = db.capture_catalog_read_view(1, b"a/").unwrap();
    assert_eq!(
        new.get(b"a/key").unwrap().value,
        Some(b"replacement".to_vec())
    );
    assert!(new.catalog_facts().unwrap().is_current());
}

#[test]
fn prepared_writers_block_catalog_certification_until_native_cleanup() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/key", b"new").unwrap();
    let mut prepared = tx
        .prepare(sto_rocksdb::RequestId {
            client: 7,
            sequence: 1,
        })
        .unwrap();
    prepared.certify().unwrap();
    let old = db.capture_catalog_read_view(1, b"a/").unwrap();
    let other = db.capture_catalog_read_view(1, b"b/").unwrap();
    assert_eq!(old.catalog_facts().unwrap().writers, 1);
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
    put(&db, 1, b"a/key", Some(b"new"), 20);
    let fresh = db.capture_catalog_read_view(1, b"a/").unwrap();
    assert_eq!(fresh.catalog_facts().unwrap().writers, 1);
    assert!(!fresh.catalog_facts().unwrap().is_current());
    assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
    assert_eq!(fresh.get(b"a/key").unwrap().value, Some(b"new".to_vec()));
    prepared.complete_distributed(time(20)).unwrap();
    assert!(fresh.catalog_facts().unwrap().is_current());
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
}
