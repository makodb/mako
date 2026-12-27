use mako_storage_api::{self as api, Mutation};
use std::ops::Bound::*;
use sto_core::clock::distributed::{CommitTime, DistributedTerm};

fn commit(mut tx: api::Participant<'_>) -> CommitTime {
    tx.lock().unwrap();
    let time = tx.timestamp().unwrap();
    tx.validate().unwrap();
    tx.install(time).unwrap();
    tx.finish(true).unwrap();
    CommitTime::new(time, DistributedTerm::new(0).unwrap())
}

#[test]
fn exported_views_survive_completion_worker_reuse_and_concurrent_callers() {
    let db = mako_storage_masstree::database().unwrap();
    let mut worker = db.worker().unwrap();
    let first = worker.create_table(api::TableConfig { id: 1 }).unwrap();
    let second = worker.create_table(api::TableConfig { id: 2 }).unwrap();
    let mut seed = worker.begin_participant(0).unwrap();
    for key in [b"a".as_slice(), b"a\0", b"b", b"z"] {
        seed.mutate(&first, 1, Mutation::Put, key, key, false)
            .unwrap();
    }
    let original_time = commit(seed);
    let mut tx = worker.begin_participant(0).unwrap();
    assert!(tx.export_read_view().is_err());
    tx.capture_read_view().unwrap();
    let original = tx.export_read_view().unwrap();
    tx.mutate(&first, 1, Mutation::Put, b"a", b"own commit", false)
        .unwrap();
    tx.mutate(&first, 1, Mutation::Remove, b"b", b"", false)
        .unwrap();
    assert!(tx.export_read_view().is_err());
    commit(tx);

    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let after_commit = tx.export_read_view().unwrap();
    tx.mutate(&first, 1, Mutation::Put, b"a", b"aborted", false)
        .unwrap();
    tx.finish(false).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    tx.mutate(&second, 2, Mutation::Put, b"unread", b"new", false)
        .unwrap();
    tx.mutate(&first, 1, Mutation::Put, b"a", b"worker reused", false)
        .unwrap();
    commit(tx);
    drop(worker);

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let row = original.get(&first, b"a").unwrap();
                assert_eq!(
                    (row.value, row.commit_time),
                    (Some(b"a".to_vec()), original_time)
                );
                assert_eq!(
                    original.get(&first, b"b").unwrap().value,
                    Some(b"b".to_vec())
                );
                assert_eq!(original.get(&second, b"unread").unwrap().value, None);
                let forward = original
                    .scan(&first, Excluded(b"a"), Included(b"b"), false, 8)
                    .unwrap();
                assert_eq!(
                    forward.iter().map(|r| r.key.as_slice()).collect::<Vec<_>>(),
                    vec![b"a\0".as_slice(), b"b"]
                );
                let mut reverse = original
                    .scan(&first, Excluded(b"a"), Included(b"b"), true, 8)
                    .unwrap();
                reverse.reverse();
                assert_eq!(forward, reverse);
                assert_eq!(
                    after_commit.get(&first, b"a").unwrap().value,
                    Some(b"own commit".to_vec())
                );
                assert_eq!(after_commit.get(&first, b"b").unwrap().value, None);
            });
        }
    });
    let facts = original.read_view_facts().unwrap();
    assert_eq!(facts.current_generation - facts.captured_generation, 4);
    assert_eq!(facts.writers, 0);
}

#[test]
fn exported_views_reject_late_and_foreign_tables_and_fenced_owners() {
    let db = mako_storage_masstree::database().unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.finish(false).unwrap();
    let late = worker.create_table(api::TableConfig { id: 2 }).unwrap();
    let (other, foreign) = std::thread::spawn(|| {
        let db = mako_storage_masstree::database().unwrap();
        let mut worker = db.worker().unwrap();
        let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
        drop(worker);
        (db, table)
    })
    .join()
    .unwrap();
    for invalid in [&late, &foreign] {
        assert_eq!(
            view.get(invalid, b"key").unwrap_err().kind,
            api::ErrorKind::InvalidUse
        );
        assert_eq!(
            view.scan(invalid, Unbounded, Unbounded, false, 1)
                .unwrap_err()
                .kind,
            api::ErrorKind::InvalidUse
        );
    }
    assert_eq!(
        view.scan(&table, Unbounded, Unbounded, false, 4097)
            .unwrap_err()
            .kind,
        api::ErrorKind::Capacity
    );
    assert_eq!(view.get(&table, b"missing").unwrap().value, None);
    db.as_any()
        .downcast_ref::<sto_masstree_api::native::Database>()
        .unwrap()
        .fence();
    assert_eq!(
        view.get(&table, b"missing").unwrap_err().kind,
        api::ErrorKind::Fatal
    );
    assert_eq!(
        view.scan(&table, Unbounded, Unbounded, false, 1)
            .unwrap_err()
            .kind,
        api::ErrorKind::Fatal
    );
    drop(other);
}

#[test]
fn live_pages_and_exported_scans_keep_deleted_rows_across_later_splits() {
    let db = mako_storage_masstree::database().unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
    let keys: Vec<_> = (0u32..128).map(|i| (i * 2).to_be_bytes()).collect();
    let mut seed = worker.begin_participant(0).unwrap();
    for key in &keys {
        seed.mutate(&table, 1, Mutation::Put, key, key, false)
            .unwrap();
    }
    let time = commit(seed);
    let mut reader = worker.begin_participant(0).unwrap();
    reader.capture_read_view().unwrap();
    let exported = reader.export_read_view().unwrap();
    let mut rows = reader
        .scan(&table, Unbounded, Unbounded, false, 7)
        .unwrap()
        .rows;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut worker = db.worker().unwrap();
                let mut writer = worker.begin_participant(0).unwrap();
                for (i, key) in keys.iter().enumerate() {
                    writer
                        .mutate(&table, 1, Mutation::Remove, key, b"", false)
                        .unwrap();
                    writer
                        .mutate(
                            &table,
                            1,
                            Mutation::Put,
                            &(i as u32 * 2 + 1).to_be_bytes(),
                            b"later",
                            false,
                        )
                        .unwrap();
                }
                commit(writer);
            })
            .join()
            .unwrap();
    });
    loop {
        let page = reader
            .scan(
                &table,
                Excluded(&rows.last().unwrap().key),
                Unbounded,
                false,
                7,
            )
            .unwrap()
            .rows;
        if page.is_empty() {
            break;
        }
        rows.extend(page);
    }
    assert_eq!(rows.len(), keys.len());
    for (row, key) in rows.iter().zip(&keys) {
        assert_eq!(
            (&row.key[..], &row.value[..], row.commit_time),
            (&key[..], &key[..], time)
        );
    }
    let mut backwards = exported
        .scan(&table, Unbounded, Unbounded, true, 256)
        .unwrap();
    backwards.reverse();
    assert_eq!(backwards, rows);
    assert!(!reader.check_read_view().unwrap().is_current());
    reader.seal_read_view().unwrap();
    assert_eq!(
        reader
            .mutate(&table, 1, Mutation::Put, b"sealed", b"no", false)
            .unwrap_err()
            .kind,
        api::ErrorKind::InvalidUse
    );
    commit(reader);
    assert_eq!(
        exported
            .scan(&table, Unbounded, Unbounded, false, 256)
            .unwrap(),
        rows
    );
}

#[test]
fn retained_point_and_range_reads_preserve_old_occ_versions_for_writes() {
    let db = mako_storage_masstree::database().unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
    for range in [false, true] {
        let mut reader = worker.begin_participant(0).unwrap();
        reader.capture_read_view().unwrap();
        let key = if range { b"range".as_slice() } else { b"point" };
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut worker = db.worker().unwrap();
                    let mut writer = worker.begin_participant(0).unwrap();
                    writer
                        .mutate(&table, 1, Mutation::Put, key, b"later", false)
                        .unwrap();
                    commit(writer);
                })
                .join()
                .unwrap();
        });
        // First access occurs after the competing commit. Even a row omitted
        // from the old range must carry its original absent-version dependency.
        if range {
            assert!(reader
                .scan(&table, Included(key), Included(key), false, 1)
                .unwrap()
                .rows
                .is_empty());
        } else {
            assert_eq!(reader.get(&table, key).unwrap().value, None);
        }
        reader
            .mutate(&table, 1, Mutation::Put, b"effect", b"must abort", false)
            .unwrap();
        reader.lock().unwrap();
        assert_eq!(
            reader.validate().unwrap_err().kind,
            api::ErrorKind::Conflict
        );
        reader.finish(false).unwrap();
        let mut check = worker.begin_participant(0).unwrap();
        assert_eq!(check.get(&table, b"effect").unwrap().value, None);
        assert_eq!(
            check.get(&table, key).unwrap().value,
            Some(b"later".to_vec())
        );
        check.finish(false).unwrap();
    }
}

#[test]
fn exported_view_capacity_is_shared_by_clones_and_released_by_last_owner() {
    let db = mako_storage_masstree::database().unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
    let mut views = Vec::new();
    for _ in 0..128 {
        let mut tx = worker.begin_participant(0).unwrap();
        tx.capture_read_view().unwrap();
        views.push(tx.export_read_view().unwrap());
        tx.finish(false).unwrap();
    }
    let mut tx = worker.begin_participant(0).unwrap();
    assert_eq!(
        tx.capture_read_view().unwrap_err().kind,
        api::ErrorKind::Capacity
    );
    let held = views.pop().unwrap();
    let clone = std::sync::Arc::clone(&held);
    drop(held);
    assert_eq!(
        tx.capture_read_view().unwrap_err().kind,
        api::ErrorKind::Capacity
    );
    drop(clone);
    tx.capture_read_view().unwrap();
    assert_eq!(tx.get(&table, b"missing").unwrap().value, None);
    tx.finish(false).unwrap();
    assert_eq!(views[0].get(&table, b"missing").unwrap().value, None);
}
