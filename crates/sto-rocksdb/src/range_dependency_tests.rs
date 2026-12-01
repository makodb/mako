use crate::{distributed::Row, Database, Error, RequestId};
use std::ops::Bound::{Excluded, Included};
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};

fn bind(
    tx: &mut super::Transaction<'_>,
    db: &std::sync::Arc<Database>,
    table: u64,
) -> crate::CatalogAlias {
    tx.bind_catalog_view(db.capture_catalog_read_view(table, b"a/").unwrap())
        .unwrap()
}

fn time(n: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + n, 0, 1).unwrap(),
        DistributedTerm::new(1).unwrap(),
    )
}
fn row(table: u64, key: &[u8], value: Option<&[u8]>, n: u64) -> Row {
    Row {
        table,
        key: key.to_vec(),
        value: value.map(Vec::from),
        commit_time: time(n),
    }
}

#[test]
fn range_evidence_covers_subsets_but_not_wider_ranges_or_other_tables() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.distributed_table(2).unwrap();
    db.apply_distributed(
        None,
        &[
            row(1, b"a", Some(b"a"), 10),
            row(1, b"a\0", None, 40),
            row(1, b"b", Some(b"b"), 30),
            row(1, b"c", None, 90),
            row(1, b"z", Some(b"z"), 70),
            row(2, b"b", Some(b"other"), 100),
        ],
        &Vec::new(),
    )
    .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert_eq!(
        tx.distributed_range_dependency(1, b"a", Some(b"c"))
            .unwrap(),
        time(40).timestamp()
    );
    // The deleted key contributes even though a bounded row scan omits it.
    assert_eq!(
        tx.scan(1, b"a", Some(b"c"), 1).unwrap(),
        vec![(b"a".to_vec(), b"a".to_vec())]
    );
    for (lower, upper) in [
        (b"a\0".as_slice(), b"b".as_slice()),
        (b"b", b"c"),
        (b"a", b"b"),
    ] {
        assert_eq!(
            tx.distributed_range_dependency(1, lower, Some(upper))
                .unwrap(),
            time(40).timestamp()
        );
    }
    assert_eq!(tx.range_dependency_scans, 1);
    assert_eq!(
        tx.distributed_range_dependency(1, b"a", Some(b"d"))
            .unwrap(),
        time(90).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 2);
    tx.distributed_range_dependency(1, b"", Some(b"d")).unwrap();
    assert_eq!(tx.range_dependency_scans, 3);
    tx.distributed_range_dependency(1, b"", None).unwrap();
    assert_eq!(tx.range_dependency_scans, 4);
    assert_eq!(
        tx.distributed_range_dependency(2, b"", None).unwrap(),
        time(100).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 5);
    assert_eq!(
        tx.distributed_range_dependency(1, b"b", Some(b"c"))
            .unwrap(),
        time(30).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 6);
    db.fence();
    assert!(matches!(
        tx.distributed_range_dependency(1, b"b", Some(b"c")),
        Err(Error::Fenced)
    ));
    tx.rollback();
}

#[test]
fn cached_range_stays_on_its_snapshot_and_still_conflicts_with_publication() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.apply_distributed(None, &[row(1, b"b", Some(b"before"), 10)], &Vec::new())
        .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert_eq!(
        tx.distributed_range_dependency(1, b"a", Some(b"z"))
            .unwrap(),
        time(10).timestamp()
    );
    db.apply_distributed(
        None,
        &[row(1, b"b", None, 20), row(1, b"c", Some(b"phantom"), 30)],
        &Vec::new(),
    )
    .unwrap();
    assert_eq!(
        tx.distributed_range_dependency(1, b"b", Some(b"d"))
            .unwrap(),
        time(10).timestamp()
    );
    assert_eq!(
        tx.scan(1, b"b", Some(b"d"), 5).unwrap(),
        vec![(b"b".to_vec(), b"before".to_vec())]
    );
    assert_eq!(tx.range_dependency_scans, 1);
    let mut prepared = tx
        .prepare(RequestId {
            client: 1,
            sequence: 1,
        })
        .unwrap();
    assert!(matches!(prepared.certify(), Err(Error::Conflict)));
    drop(prepared);
    let mut fresh = worker.begin().unwrap();
    assert_eq!(
        fresh
            .distributed_range_dependency(1, b"a", Some(b"z"))
            .unwrap(),
        time(30).timestamp()
    );
    assert_eq!(fresh.range_dependency_scans, 1);
    fresh.rollback();
}

#[test]
fn thousands_of_continuation_bounds_use_one_timestamp_scan() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let rows = (0u64..4096)
        .map(|n| row(1, &n.to_be_bytes(), Some(b"value"), n + 1))
        .collect::<Vec<_>>();
    db.apply_distributed(None, &rows, &Vec::new()).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    for n in 0u64..4096 {
        assert_eq!(
            tx.distributed_range_dependency(1, &n.to_be_bytes(), None)
                .unwrap(),
            time(4096).timestamp()
        );
    }
    assert_eq!(
        tx.range_dependency_scans, 1,
        "pagination must not rescan the remaining timestamps for each row"
    );
    tx.rollback();
}

#[test]
fn readonly_scans_do_not_walk_existing_point_observations() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let rows = (0u64..1024)
        .map(|n| row(1, &n.to_be_bytes(), Some(b"value"), n + 1))
        .collect::<Vec<_>>();
    db.apply_distributed(None, &rows, &Vec::new()).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    for n in 0u64..1024 {
        assert_eq!(
            tx.get(1, &n.to_be_bytes()).unwrap().as_deref(),
            Some(b"value".as_slice())
        );
    }
    for n in (0u64..1024).step_by(31) {
        assert_eq!(
            tx.scan(1, &n.to_be_bytes(), None, 1).unwrap(),
            vec![(n.to_be_bytes().to_vec(), b"value".to_vec())]
        );
        assert_eq!(
            tx.reverse_scan(1, b"", Some(&(n + 1).to_be_bytes()), 1)
                .unwrap(),
            vec![(n.to_be_bytes().to_vec(), b"value".to_vec())]
        );
    }
    assert_eq!(
        tx.scan_intent_visits, 0,
        "a read-only scan has no private intents to merge"
    );
    tx.rollback();
}

#[test]
fn scans_merge_new_intents_after_readonly_scans() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.distributed_table(2).unwrap();
    db.apply_distributed(
        None,
        &[
            row(1, b"a", Some(b"A"), 1),
            row(1, b"c", Some(b"C"), 2),
            row(1, b"e", Some(b"E"), 3),
        ],
        &Vec::new(),
    )
    .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    assert_eq!(
        tx.scan(1, b"a", Some(b"z"), 1).unwrap(),
        vec![(b"a".to_vec(), b"A".to_vec())]
    );
    tx.put(1, b"a", b"changed").unwrap();
    tx.put(1, b"b", b"B").unwrap();
    tx.delete(1, b"c").unwrap();
    tx.delete(1, b"d").unwrap();
    tx.put(2, b"x", b"another table").unwrap();
    let expected = vec![
        (b"a".to_vec(), b"changed".to_vec()),
        (b"b".to_vec(), b"B".to_vec()),
        (b"e".to_vec(), b"E".to_vec()),
    ];
    assert_eq!(tx.scan(1, b"a", Some(b"z"), 20).unwrap(), expected);
    assert_eq!(
        tx.reverse_scan(1, b"a", Some(b"z"), 2).unwrap(),
        expected.into_iter().rev().take(2).collect::<Vec<_>>()
    );
    assert!(tx.scan_intent_visits > 0);
    tx.rollback();
}

#[test]
fn alias_range_evidence_covers_normalized_subsets_and_keeps_lifetime_checks() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.apply_distributed(
        None,
        &[
            row(1, b"a/a", Some(b"a"), 10),
            row(1, b"a/a\0", None, 40),
            row(1, b"a/b", Some(b"b"), 30),
            row(1, b"a/c", None, 90),
        ],
        &Vec::new(),
    )
    .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1);
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/a"), Excluded(b"a/c"))
            .unwrap(),
        time(40).timestamp()
    );
    assert_eq!(
        tx.catalog_scan(&alias, Included(b"a/a"), Excluded(b"a/c"), false, 1)
            .unwrap()[0]
            .key,
        b"a/a"
    );
    for (lower, upper) in [
        (Excluded(b"a/a".as_slice()), Included(b"a/b".as_slice())),
        (Included(b"a/b".as_slice()), Excluded(b"a/c".as_slice())),
    ] {
        assert_eq!(
            tx.catalog_range_dependency(&alias, lower, upper).unwrap(),
            time(40).timestamp()
        );
    }
    assert_eq!(tx.range_dependency_scans, 1);
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/a"), Included(b"a/c"))
            .unwrap(),
        time(90).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 2);
    assert_eq!(
        tx.catalog_range_dependency(&alias, Excluded(b"a/c"), Included(b"a/c"))
            .unwrap(),
        MakoTimestamp::ZERO
    );
    assert!(tx
        .catalog_range_dependency(&alias, Included(b"a/a"), Excluded(b"b"))
        .is_err());
    assert_eq!(tx.range_dependency_scans, 2);
    db.fence();
    assert!(matches!(
        tx.catalog_range_dependency(&alias, Included(b"a/b"), Excluded(b"a/c")),
        Err(Error::Fenced)
    ));
    tx.rollback();
}

#[test]
fn alias_range_evidence_is_separate_for_duplicate_captures_tables_and_legacy_reads() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.distributed_table(2).unwrap();
    db.apply_distributed(
        None,
        &[
            row(1, b"a/key", Some(b"old"), 10),
            row(2, b"a/key", None, 80),
        ],
        &Vec::new(),
    )
    .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let old = bind(&mut tx, &db, 1);
    assert_eq!(
        tx.catalog_range_dependency(&old, Included(b"a/"), Excluded(b"a0"))
            .unwrap(),
        time(10).timestamp()
    );
    db.apply_distributed(None, &[row(1, b"a/key", None, 30)], &Vec::new())
        .unwrap();
    let fresh = bind(&mut tx, &db, 1);
    let other = bind(&mut tx, &db, 2);
    for (alias, timestamp) in [(&fresh, 30), (&old, 10), (&other, 80), (&fresh, 30)] {
        assert_eq!(
            tx.catalog_range_dependency(alias, Included(b"a/"), Excluded(b"a0"))
                .unwrap(),
            time(timestamp).timestamp()
        );
    }
    assert_eq!(tx.range_dependency_scans, 3);
    assert_eq!(
        tx.distributed_range_dependency(1, b"a/", Some(b"a0"))
            .unwrap(),
        time(10).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 4);
    tx.rollback();
}

#[test]
fn cached_alias_range_still_certifies_the_original_writer_predicate() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"old"), 10)], &Vec::new())
        .unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1);
    assert_eq!(
        tx.adopt_catalog_writer(&alias).unwrap(),
        crate::CatalogAdmission::Admitted
    );
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/"), Excluded(b"a0"))
            .unwrap(),
        time(10).timestamp()
    );
    db.apply_distributed(None, &[row(1, b"a/phantom", Some(b"new"), 30)], &Vec::new())
        .unwrap();
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/k"), Excluded(b"a/z"))
            .unwrap(),
        time(10).timestamp()
    );
    assert_eq!(tx.range_dependency_scans, 1);
    match tx.prepare(RequestId {
        client: 1,
        sequence: 1,
    }) {
        Err(Error::Conflict) => (),
        Ok(mut prepared) => assert!(matches!(prepared.certify(), Err(Error::Conflict))),
        Err(error) => panic!("unexpected prepare failure: {error}"),
    };
}

#[test]
fn thousands_of_alias_continuation_bounds_use_one_timestamp_scan() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(dir.path(), 7, true).unwrap();
    db.distributed_table(1).unwrap();
    let key = |n: u64| [b"a/".as_slice(), &n.to_be_bytes()].concat();
    let rows = (0u64..4096)
        .map(|n| row(1, &key(n), Some(b"value"), n + 1))
        .collect::<Vec<_>>();
    db.apply_distributed(None, &rows, &Vec::new()).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1);
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/"), Excluded(b"a0"))
            .unwrap(),
        time(4096).timestamp()
    );
    for n in 0u64..4096 {
        assert_eq!(
            tx.catalog_range_dependency(&alias, Excluded(&key(n)), Excluded(b"a0"))
                .unwrap(),
            time(4096).timestamp()
        );
        assert_eq!(
            tx.catalog_range_dependency(&alias, Included(b"a/"), Included(&key(n)))
                .unwrap(),
            time(4096).timestamp()
        );
    }
    assert_eq!(
        tx.range_dependency_scans, 1,
        "pagination must not rescan timestamps within the same immutable alias"
    );
    tx.rollback();
}
