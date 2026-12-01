#![cfg(mtree_native_integration)]
use std::ops::Bound::*;
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_masstree_api::native::*;

fn time(physical: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + physical, 123, 1).unwrap(),
        DistributedTerm::new(1).unwrap(),
    )
}

#[test]
fn catalog_views_keep_independent_bases_and_native_table_identity() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let table2 = worker.create_table(TableConfig::default()).unwrap();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(10))
        .unwrap();
    worker.replay(&table, b"a/deleted", None, time(10)).unwrap();
    let old = db.capture_catalog_read_view(&table, b"a/").unwrap();
    let other = db.capture_catalog_read_view(&table, b"b/").unwrap();
    let second_table = db.capture_catalog_read_view(&table2, b"a/").unwrap();
    assert!(old.belongs_to(&db));
    assert!(old.table().belongs_to(&db));
    assert_eq!(old.prefix(), b"a/");
    worker
        .replay(&table, b"a/key", Some(b"new"), time(20))
        .unwrap();
    worker
        .replay(&table, b"a/deleted", Some(b"restored"), time(30))
        .unwrap();
    let fresh = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(fresh.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
    assert!(second_table.catalog_facts().unwrap().is_current());
    let facts = other.read_view_facts().unwrap();
    assert!(facts.current_generation > facts.captured_generation);
    assert_eq!(old.get(b"a/deleted").unwrap().commit_time, time(10));
    assert_eq!(old.get(b"a/deleted").unwrap().value, None);
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    tx.mutate(&table, 1, Mutation::Put, b"a/key", b"private", false)
        .unwrap();
    let private = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert_eq!(private.get(b"a/key").unwrap().value, Some(b"new".to_vec()));
    assert_eq!(
        tx.get(&table, b"a/key").unwrap().value,
        Some(b"private".to_vec())
    );
    assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
    tx.finish(false).unwrap();
    drop(worker);
    drop(table);
    drop(table2);
    drop(db);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
                assert_eq!(fresh.get(b"a/key").unwrap().value, Some(b"new".to_vec()));
            });
        }
    });
}

#[test]
fn catalog_view_reads_enforce_binary_bounds_and_native_limits() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    for key in [
        b"a\xff".as_slice(),
        b"a\xff\0",
        b"a\xffz",
        b"b",
        b"\xff",
        b"\xff\xff",
    ] {
        worker.replay(&table, key, Some(key), time(10)).unwrap();
    }
    let view = db.capture_catalog_read_view(&table, b"a\xff").unwrap();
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
                assert_eq!(
                    view.scan(lower, upper, reverse, limit).unwrap_err().kind,
                    ErrorKind::InvalidUse
                );
            }
        }
    }
    assert_eq!(view.get(b"b").unwrap_err().kind, ErrorKind::InvalidUse);
    let mut long = b"a\xff".to_vec();
    long.resize(sto_core::limits::MAX_KEY + 1, 0);
    assert_eq!(view.get(&long).unwrap_err().kind, ErrorKind::Capacity);
    assert_eq!(
        view.scan(Included(b"a\xff"), Excluded(b"b"), false, 4097)
            .unwrap_err()
            .kind,
        ErrorKind::Capacity
    );
    let high = db.capture_catalog_read_view(&table, b"\xff").unwrap();
    assert_eq!(
        high.scan(Included(b"\xff"), Unbounded, true, 8)
            .unwrap()
            .len(),
        2
    );
    let all = db.capture_catalog_read_view(&table, b"").unwrap();
    assert_eq!(all.scan(Unbounded, Unbounded, false, 8).unwrap().len(), 6);
    db.fence();
    assert_eq!(view.get(b"a\xff").unwrap_err().kind, ErrorKind::Fatal);
    assert_eq!(
        view.scan(Included(b"a\xff"), Excluded(b"b"), false, 0)
            .unwrap_err()
            .kind,
        ErrorKind::Fatal
    );
    assert_eq!(view.catalog_facts().unwrap_err().kind, ErrorKind::Fatal);
}

#[test]
fn failed_catalog_captures_release_reservations_and_clones_share_budgets() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let mut physical: Vec<_> = (0..128).map(|_| db.capture_read_view().unwrap()).collect();
    for _ in 0..256 {
        assert_eq!(
            db.capture_catalog_read_view(&table, b"a/")
                .err()
                .unwrap()
                .kind,
            ErrorKind::Capacity
        );
    }
    drop(physical.pop());
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    let copy = view.clone();
    drop(view);
    assert_eq!(
        db.capture_read_view().err().unwrap().kind,
        ErrorKind::Capacity
    );
    assert_eq!(copy.get(b"a/missing").unwrap().value, None);
    drop(copy);
    drop(physical);
    let views: Vec<_> = (0..128)
        .map(|_| db.capture_catalog_read_view(&table, b"a/").unwrap())
        .collect();
    assert!(views
        .iter()
        .all(|v| v.catalog_facts().unwrap().is_current()));
    assert_eq!(
        db.capture_catalog_read_view(&table, b"a/")
            .err()
            .unwrap()
            .kind,
        ErrorKind::Capacity
    );
    drop(views);
    assert!(db
        .capture_catalog_read_view(&table, b"a/")
        .unwrap()
        .catalog_facts()
        .unwrap()
        .is_current());
}

#[test]
fn read_lane_capacity_failure_releases_catalog_and_physical_pins() {
    let db = Database::new(DatabaseConfig {
        max_threads: 1,
        ..Default::default()
    })
    .unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let before = tx.check_read_view().unwrap();
    for _ in 0..256 {
        let failure = db.capture_catalog_read_view(&table, b"a/").err().unwrap();
        assert_eq!(failure.kind, ErrorKind::Capacity);
        assert_eq!(failure.message, "Native(ThreadLimit)");
    }
    assert_eq!(tx.check_read_view().unwrap(), before);
    assert_eq!(tx.get(&table, b"a/missing").unwrap().value, None);
    tx.finish(false).unwrap();
}

#[test]
fn foreign_tables_and_oversize_scopes_do_not_consume_catalog_view_capacity() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    drop(worker);
    let foreign = Database::new(DatabaseConfig::default()).unwrap();
    assert!(!view.belongs_to(&foreign));
    for _ in 0..256 {
        assert_eq!(
            foreign
                .capture_catalog_read_view(&table, b"a/")
                .err()
                .unwrap()
                .kind,
            ErrorKind::InvalidUse
        );
        assert_eq!(
            db.capture_catalog_read_view(&table, &vec![0; sto_core::limits::MAX_KEY + 1])
                .err()
                .unwrap()
                .kind,
            ErrorKind::Capacity
        );
    }
    assert_eq!(view.get(b"a/missing").unwrap().value, None);
    let views: Vec<_> = (1..128)
        .map(|_| db.capture_catalog_read_view(&table, b"a/").unwrap())
        .collect();
    assert!(views
        .iter()
        .all(|v| v.catalog_facts().unwrap().is_current()));
    db.fence();
    assert_eq!(view.check_lifetime().unwrap_err().kind, ErrorKind::Fatal);
    assert_eq!(view.read_view_facts().unwrap_err().kind, ErrorKind::Fatal);
    assert_eq!(
        db.capture_catalog_read_view(&table, b"a/")
            .err()
            .unwrap()
            .kind,
        ErrorKind::Fatal
    );
}

#[test]
fn prepared_writers_and_installing_captures_preserve_old_catalog_reads() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(10))
        .unwrap();
    let other = db.capture_catalog_read_view(&table, b"b/").unwrap();
    let mut tx = worker.begin_participant(1).unwrap();
    tx.mutate(&table, 1, Mutation::Put, b"a/key", b"new", false)
        .unwrap();
    tx.lock().unwrap();
    let old = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert_eq!(old.catalog_facts().unwrap().writers, 1);
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
    let time = tx.timestamp().unwrap();
    tx.validate().unwrap();
    tx.install(time).unwrap();
    assert_eq!(old.catalog_facts().unwrap().writers, 1);
    assert_eq!(
        old.catalog_facts().unwrap().current,
        old.catalog_facts().unwrap().captured + 1
    );
    assert_eq!(old.get(b"a/key").unwrap().value, Some(b"old".to_vec()));
    for _ in 0..256 {
        assert_eq!(
            db.capture_catalog_read_view(&table, b"a/")
                .err()
                .unwrap()
                .kind,
            ErrorKind::Conflict
        );
    }
    tx.finish(true).unwrap();
    let fresh = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert_eq!(fresh.get(b"a/key").unwrap().value, Some(b"new".to_vec()));
    assert!(fresh.catalog_facts().unwrap().is_current());
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
}
