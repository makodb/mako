#![cfg(mtree_native_integration)]

use std::ops::Bound;
use sto_masstree_api::native::*;

fn key(prefix: u64, suffix: u8) -> Vec<u8> {
    let mut key = prefix.to_be_bytes().to_vec();
    key.resize(128, 0);
    key.push(suffix);
    key
}

fn populate(worker: &mut Worker, table: &Table) -> Vec<Vec<u8>> {
    let mut keys = Vec::new();
    for prefix in 0..64 {
        let mut tx = worker.begin().unwrap();
        for suffix in [0, 2] {
            let key = key(prefix, suffix);
            tx.put(table, &key, b"old").unwrap();
            keys.push(key);
        }
        tx.commit().unwrap();
    }
    keys
}

fn concurrent_put(db: Database, table: Table, key: Vec<u8>) {
    std::thread::spawn(move || {
        let mut worker = db.worker().unwrap();
        let mut tx = worker.begin().unwrap();
        tx.put(&table, &key, b"new").unwrap();
        tx.commit().unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn layered_short_pages_certify_phantoms_in_first_middle_and_last_ranges() {
    for reverse in [false, true] {
        for prefix in [0, 31, 63] {
            let db = Database::new(DatabaseConfig {
                max_items_per_txn: 12000,
                ..Default::default()
            })
            .unwrap();
            let mut worker = db.worker().unwrap();
            let table = worker.create_table(TableConfig::default()).unwrap();
            let keys = populate(&mut worker, &table);
            let mut tx = worker.begin().unwrap();
            let scan = tx
                .scan(&table, Bound::Unbounded, Bound::Unbounded, reverse, 200)
                .unwrap();
            let mut expected = keys;
            if reverse {
                expected.reverse();
            }
            assert_eq!(
                scan.iter().map(|row| row.0.clone()).collect::<Vec<_>>(),
                expected
            );
            tx.put(&table, b"private", b"must abort").unwrap();
            concurrent_put(db.clone(), table.clone(), key(prefix, 1));
            assert_eq!(tx.commit().unwrap_err().kind, ErrorKind::Conflict);
            let mut tx = worker.begin().unwrap();
            assert_eq!(tx.get(&table, b"private").unwrap(), None);
            assert_eq!(
                tx.get(&table, &key(prefix, 1)).unwrap(),
                Some(b"new".to_vec())
            );
            tx.commit().unwrap();
        }
    }
}

#[test]
fn layered_short_pages_do_not_certify_unrelated_suffix_leaves() {
    for reverse in [false, true] {
        let db = Database::new(DatabaseConfig {
            max_items_per_txn: 12000,
            ..Default::default()
        })
        .unwrap();
        let mut worker = db.worker().unwrap();
        let table = worker.create_table(TableConfig::default()).unwrap();
        populate(&mut worker, &table);
        let upper = key(40, 0);
        let mut tx = worker.begin().unwrap();
        assert_eq!(
            tx.scan(
                &table,
                Bound::Unbounded,
                Bound::Excluded(&upper),
                reverse,
                200
            )
            .unwrap()
            .len(),
            80
        );
        concurrent_put(db.clone(), table.clone(), key(63, 1));
        tx.commit().unwrap();
    }
}

#[test]
fn layered_checkpoint_pages_and_exported_reads_keep_all_rows() {
    let db = Database::new(DatabaseConfig {
        max_items_per_txn: 12000,
        ..Default::default()
    })
    .unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let keys = populate(&mut worker, &table);
    let mut checkpointed = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = worker
            .checkpoint_page(&table, after.as_deref(), 128)
            .unwrap();
        after = page.rows.last().map(|row| row.key.clone());
        checkpointed.extend(page.rows.into_iter().map(|row| row.key));
        if page.end {
            break;
        }
        assert!(after.is_some());
    }
    assert_eq!(checkpointed, keys);
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.finish(false).unwrap();
    concurrent_put(db.clone(), table.clone(), key(31, 1));
    concurrent_put(db.clone(), table.clone(), key(31, 0));
    for reverse in [false, true] {
        let scan = view
            .scan(&table, Bound::Unbounded, Bound::Unbounded, reverse, 200)
            .unwrap();
        let mut expected = keys.clone();
        if reverse {
            expected.reverse();
        }
        assert_eq!(
            scan.iter().map(|row| row.key.clone()).collect::<Vec<_>>(),
            expected
        );
        assert!(scan.iter().all(|row| row.value == b"old"));
    }
}
