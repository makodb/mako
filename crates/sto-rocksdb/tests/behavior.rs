use std::sync::Arc;
use sto_rocksdb::{
    Command, CommandBody, Database, Error, OutcomeKind, Position, RequestId, Transaction, Worker,
};

fn request(sequence: u64) -> RequestId {
    RequestId {
        client: 41,
        sequence,
    }
}
fn position(index: u64) -> Position {
    Position { index, term: 3 }
}
fn table(db: &Database, index: u64, name: &str) -> (u64, Vec<u8>) {
    let command = Command::create_table(db.group(), request(index), name.to_owned())
        .unwrap()
        .encode()
        .unwrap();
    let result = db
        .apply(position(index), &command)
        .unwrap()
        .outcome
        .unwrap();
    let OutcomeKind::Table(id) = result.kind else {
        panic!("catalog outcome")
    };
    (id, command)
}
fn commit(db: &Database, txn: Transaction<'_>, sequence: u64, index: u64) -> Vec<u8> {
    let mut prepared = txn.prepare(request(sequence)).unwrap();
    prepared.certify().unwrap();
    prepared.mark_submitted().unwrap();
    let bytes = prepared.take_bytes().unwrap();
    prepared.mark_committed().unwrap();
    db.apply(position(index), &bytes).unwrap();
    assert_eq!(prepared.complete_applied().unwrap(), position(index));
    bytes
}
// A runtime permits one attached worker per owning thread. Construct and drop
// the worker inside its lane; neither workers nor borrowed transactions move.
fn on_worker<R: Send>(db: &Arc<Database>, operation: impl FnOnce(&mut Worker) -> R + Send) -> R {
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let mut worker = db.attach_worker().unwrap();
                operation(&mut worker)
            })
            .join()
            .unwrap()
    })
}
fn read(db: &Arc<Database>, table: u64, key: &[u8]) -> Option<Vec<u8>> {
    on_worker(db, |worker| {
        let mut txn = worker.begin().unwrap();
        let value = txn.get(table, key).unwrap();
        let mut prepared = txn.prepare(request(9000)).unwrap();
        assert!(prepared.is_read_only());
        prepared.certify().unwrap();
        prepared.complete_read_only().unwrap();
        value
    })
}

#[test]
#[cfg(feature = "test-hooks")]
fn retained_view_metadata_cannot_miss_a_writer_finishing_between_loads() {
    let directory = tempfile::tempdir().unwrap().keep();
    eprintln!("retained-view fixture: {}", directory.display());
    let db = Database::open(&directory, 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin().unwrap();
    let before = reader.read_view_facts().unwrap();
    assert_eq!(before.captured_generation, before.current_generation);
    assert_eq!(before.writers, 0);

    let facts = reader
        .read_view_facts_after_reservations(|| {
            on_worker(&db, |writer| {
                let mut tx = writer.begin().unwrap();
                tx.put(table, b"unread", b"new").unwrap();
                commit(&db, tx, 2, 2);
            });
        })
        .unwrap();
    assert_eq!(facts.writers, 0, "sampled before the writer acquired locks");
    assert_ne!(facts.captured_generation, facts.current_generation);
    assert_eq!(reader.get(table, b"unread").unwrap(), None);
    reader.rollback();
    assert_eq!(read(&db, table, b"unread"), Some(b"new".to_vec()));
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn retained_view_metadata_observes_reservations_before_a_prepared_writer_finishes() {
    let directory = tempfile::tempdir().unwrap().keep();
    eprintln!("retained-view fixture: {}", directory.display());
    let db = Database::open(&directory, 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin().unwrap();
    std::thread::scope(|scope| {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let (finish_tx, finish_rx) = std::sync::mpsc::sync_channel(1);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        let database = Arc::clone(&db);
        let timeout = std::time::Duration::from_secs(10);
        let writer = scope.spawn(move || {
            let mut worker = database.attach_worker().unwrap();
            let mut tx = worker.begin().unwrap();
            tx.put(table, b"unread", b"new").unwrap();
            let mut prepared = tx.prepare(request(2)).unwrap();
            prepared.certify().unwrap();
            ready_tx.send(()).unwrap();
            finish_rx.recv_timeout(timeout).unwrap();
            prepared.mark_submitted().unwrap();
            let bytes = prepared.take_bytes().unwrap();
            prepared.mark_committed().unwrap();
            database.apply(position(2), &bytes).unwrap();
            prepared.complete_applied().unwrap();
            done_tx.send(()).unwrap();
        });
        ready_rx.recv_timeout(timeout).unwrap();
        let pending = reader.read_view_facts().unwrap();
        assert!(pending.writers > 0);
        assert_eq!(pending.captured_generation, pending.current_generation);
        let observed = reader
            .read_view_facts_after_reservations(|| {
                finish_tx.send(()).unwrap();
                done_rx.recv_timeout(timeout).unwrap();
            })
            .unwrap();
        // These facts straddle the installation. Reading generation first and
        // reservations second would falsely report the old view as current.
        assert!(observed.writers > 0);
        assert_ne!(observed.captured_generation, observed.current_generation);
        writer.join().unwrap();
    });
    assert_eq!(reader.read_view_facts().unwrap().writers, 0);
    assert_eq!(reader.get(table, b"unread").unwrap(), None);
    reader.rollback();
    drop(worker);
    drop(db);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn real_rows_intents_rollback_and_multiple_tables() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (first, _) = table(&db, 1, "first");
    let (second, _) = table(&db, 2, "second");
    let mut worker = db.attach_worker().unwrap();
    let mut txn = worker.begin().unwrap();
    assert!(!txn.exists(first, b"a").unwrap());
    txn.insert(first, b"a", b"one").unwrap();
    txn.put(first, b"a", b"two").unwrap();
    txn.put(second, b"a", b"other").unwrap();
    assert_eq!(txn.get(first, b"a").unwrap(), Some(b"two".to_vec()));
    assert_eq!(txn.get(second, b"a").unwrap(), Some(b"other".to_vec()));
    commit(&db, txn, 3, 3);
    assert_eq!(db.count(first).unwrap(), 1);
    assert_eq!(db.count(second).unwrap(), 1);
    let mut txn = worker.begin().unwrap();
    txn.delete(first, b"a").unwrap();
    assert!(!txn.exists(first, b"a").unwrap());
    txn.insert(first, b"a", b"replacement").unwrap();
    txn.rollback();
    assert_eq!(read(&db, first, b"a"), Some(b"two".to_vec()));
    let mut txn = worker.begin().unwrap();
    txn.delete(first, b"a").unwrap();
    commit(&db, txn, 4, 4);
    assert_eq!(read(&db, first, b"a"), None);
    assert_eq!(db.count(first).unwrap(), 0);
    assert_eq!(db.lookup_table("first").unwrap().unwrap().id, first);
    let (duplicate, _) = table(&db, 5, "first");
    assert_eq!(duplicate, first);
    assert_eq!(db.list_tables().unwrap().len(), 2);
}

#[test]
fn snapshot_repeatable_reads_and_absence_aba_conflict() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut old_worker = db.attach_worker().unwrap();
    let mut old = old_worker.begin().unwrap();
    assert_eq!(old.get(table, b"aba").unwrap(), None);
    on_worker(&db, |writer| {
        let mut insert = writer.begin().unwrap();
        insert.put(table, b"aba", b"temporary").unwrap();
        commit(&db, insert, 2, 2);
        let mut delete = writer.begin().unwrap();
        delete.delete(table, b"aba").unwrap();
        commit(&db, delete, 3, 3);
    });
    assert_eq!(old.get(table, b"aba").unwrap(), None);
    old.put(table, b"other", b"must-not-appear").unwrap();
    let mut prepared = old.prepare(request(4)).unwrap();
    assert!(matches!(prepared.certify(), Err(Error::Conflict)));
    drop(prepared);
    assert_eq!(read(&db, table, b"other"), None);
    assert_eq!(db.count(table).unwrap(), 0);
}

#[test]
fn snapshot_read_certifies_its_original_position_across_commits() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut worker = db.attach_worker().unwrap();
    let mut seed = worker.begin().unwrap();
    seed.put(table, b"a", b"old-a").unwrap();
    seed.put(table, b"c", b"old-c").unwrap();
    commit(&db, seed, 2, 2);
    let mut reader = worker.begin_snapshot_read().unwrap();
    assert_eq!(reader.get(table, b"a").unwrap(), Some(b"old-a".to_vec()));
    assert!(!reader.exists(table, b"b").unwrap());
    on_worker(&db, |writer| {
        let mut change = writer.begin().unwrap();
        change.put(table, b"a", b"new-a").unwrap();
        change.put(table, b"b", b"new-b").unwrap();
        change.delete(table, b"c").unwrap();
        commit(&db, change, 3, 3);
    });
    // Reads first performed after the commit still use the original snapshot.
    assert_eq!(reader.get(table, b"c").unwrap(), Some(b"old-c".to_vec()));
    assert_eq!(reader.get_read_only(table, b"b").unwrap(), None);
    assert_eq!(reader.get(table, b"a").unwrap(), Some(b"old-a".to_vec()));
    let ascending = vec![
        (b"a".to_vec(), b"old-a".to_vec()),
        (b"c".to_vec(), b"old-c".to_vec()),
    ];
    assert_eq!(reader.scan(table, b"", None, 10).unwrap(), ascending);
    let mut descending = ascending.clone();
    descending.reverse();
    assert_eq!(
        reader.reverse_scan(table, b"", None, 10).unwrap(),
        descending
    );
    for reverse in [false, true] {
        let mut visited = Vec::new();
        reader
            .visit_read_only(table, b"", None, reverse, |key, value| {
                visited.push((key.to_vec(), value.to_vec()));
                true
            })
            .unwrap();
        assert_eq!(
            visited,
            if reverse { &descending } else { &ascending }.clone()
        );
    }
    let mut prepared = reader.prepare(request(90)).unwrap();
    assert!(prepared.is_read_only());
    assert!(prepared.complete_read_only().is_err());
    prepared.certify().unwrap();
    assert!(prepared.take_bytes().is_err());
    // Certification acquires no write/range reservations, so a writer can
    // commit even while this read's certified result has not been completed.
    on_worker(&db, |writer| {
        let mut change = writer.begin().unwrap();
        change.delete(table, b"b").unwrap();
        commit(&db, change, 4, 4);
    });
    assert_eq!(prepared.complete_read_only().unwrap(), position(2));
    drop(prepared);
    assert_eq!(db.applied().unwrap(), position(4));
    let mut fresh = worker.begin_snapshot_read().unwrap();
    assert_eq!(fresh.get(table, b"a").unwrap(), Some(b"new-a".to_vec()));
    assert_eq!(fresh.get(table, b"b").unwrap(), None);
    let mut fresh = fresh.prepare(request(91)).unwrap();
    fresh.certify().unwrap();
    assert_eq!(fresh.complete_read_only().unwrap(), position(4));
}

#[test]
fn retained_read_snapshot_moves_between_workers_and_keeps_current_catalog_reads() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let view = on_worker(&db, |worker| {
        let mut seed = worker.begin().unwrap();
        seed.put(table, b"a", b"old-a").unwrap();
        seed.put(table, b"c", b"old-c").unwrap();
        commit(&db, seed, 2, 2);
        let mut read = worker.begin_snapshot_read().unwrap();
        let view = read.capture_read_snapshot().unwrap();
        read.rollback();
        view
    });
    on_worker(&db, |worker| {
        let mut change = worker.begin().unwrap();
        change.put(table, b"a", b"new-a").unwrap();
        change.put(table, b"b", b"new-b").unwrap();
        change.delete(table, b"c").unwrap();
        commit(&db, change, 3, 3);
    });
    on_worker(&db, |worker| {
        let mut read = worker.begin_snapshot_read().unwrap();
        let fresh = read.capture_read_snapshot().unwrap();
        assert!(read
            .replace_read_snapshot(Some(view.clone()))
            .unwrap()
            .is_none());
        assert_eq!(read.get(table, b"a").unwrap(), Some(b"new-a".to_vec()));
        assert_eq!(
            read.get_read_only(table, b"a").unwrap(),
            Some(b"old-a".to_vec())
        );
        assert_eq!(read.get_read_only(table, b"b").unwrap(), None);
        for reverse in [false, true] {
            let mut rows = Vec::new();
            read.visit_read_only(table, b"", None, reverse, |key, value| {
                rows.push((key.to_vec(), value.to_vec()));
                true
            })
            .unwrap();
            let mut expected = vec![
                (b"a".to_vec(), b"old-a".to_vec()),
                (b"c".to_vec(), b"old-c".to_vec()),
            ];
            if reverse {
                expected.reverse();
            }
            assert_eq!(rows, expected);
        }
        let prior = read.replace_read_snapshot(Some(fresh)).unwrap();
        assert_eq!(
            read.get_read_only(table, b"b").unwrap(),
            Some(b"new-b".to_vec())
        );
        read.replace_read_snapshot(prior).unwrap();
        assert_eq!(
            read.get_read_only(table, b"c").unwrap(),
            Some(b"old-c".to_vec())
        );
        read.replace_read_snapshot(None).unwrap();
        assert_eq!(read.get_read_only(table, b"c").unwrap(), None);
        let mut prepared = read.prepare(request(90)).unwrap();
        prepared.certify().unwrap();
        assert_eq!(prepared.complete_read_only().unwrap(), position(3));
    });
    assert_eq!(db.applied().unwrap(), position(3));
}

#[test]
fn retained_read_snapshot_rejects_writers_other_databases_and_future_views() {
    let directory = tempfile::tempdir().unwrap();
    let other_directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let other = Database::open(other_directory.path(), 7, true).unwrap();
    let (table_id, _) = table(&db, 1, "rows");
    table(&other, 1, "rows");
    let foreign = on_worker(&other, |worker| {
        let mut read = worker.begin_snapshot_read().unwrap();
        let view = read.capture_read_snapshot().unwrap();
        read.rollback();
        view
    });
    let mut worker = db.attach_worker().unwrap();
    let mut write = worker.begin().unwrap();
    assert!(write.capture_read_snapshot().is_err());
    assert!(write.prepare(request(90)).is_err());
    let mut read = worker.begin_snapshot_read().unwrap();
    assert!(read.replace_read_snapshot(Some(foreign)).is_err());
    assert!(read.prepare(request(91)).is_err());
    let mut old = worker.begin_snapshot_read().unwrap();
    let future = on_worker(&db, |writer| {
        let mut write = writer.begin().unwrap();
        write.put(table_id, b"a", b"new").unwrap();
        commit(&db, write, 2, 2);
        let mut read = writer.begin_snapshot_read().unwrap();
        let view = read.capture_read_snapshot().unwrap();
        read.rollback();
        view
    });
    assert!(old.replace_read_snapshot(Some(future.clone())).is_err());
    assert!(old.prepare(request(92)).is_err());
    let mut read = worker.begin_snapshot_read().unwrap();
    read.replace_read_snapshot(Some(future)).unwrap();
    assert!(read.put(table_id, b"a", b"forbidden").is_err());
    read.replace_read_snapshot(None).unwrap();
    assert!(read.prepare(request(93)).is_err());
    let mut verify = worker.begin_snapshot_read().unwrap();
    assert_eq!(verify.get(table_id, b"a").unwrap(), Some(b"new".to_vec()));
    verify.rollback();
}

#[test]
fn retained_read_snapshot_pins_files_and_rejects_checkpoint_replacement() {
    let source_directory = tempfile::tempdir().unwrap();
    let target_directory = tempfile::tempdir().unwrap();
    let artifact = tempfile::tempdir().unwrap();
    let source = Database::open(source_directory.path(), 7, true).unwrap();
    let target = Database::open(target_directory.path(), 7, true).unwrap();
    let (table, catalog) = table(&source, 1, "rows");
    target.apply(position(1), &catalog).unwrap();
    let view = on_worker(&target, |worker| {
        let mut read = worker.begin_snapshot_read().unwrap();
        let view = read.capture_read_snapshot().unwrap();
        read.rollback();
        view
    });
    on_worker(&source, |worker| {
        let mut write = worker.begin().unwrap();
        write.put(table, b"a", b"checkpoint").unwrap();
        commit(&source, write, 2, 2);
    });
    let checkpoint = artifact.path().join("snapshot");
    source.create_checkpoint(&checkpoint, position(2)).unwrap();
    target.publish_checkpoint(&checkpoint, position(2)).unwrap();
    assert_eq!(target.reclaim_generations().unwrap(), 0);
    on_worker(&target, |worker| {
        let mut read = worker.begin_snapshot_read().unwrap();
        assert!(read.replace_read_snapshot(Some(view.clone())).is_err());
        assert!(read.prepare(request(90)).is_err());
    });
    drop(view);
    assert_eq!(target.reclaim_generations().unwrap(), 1);
    assert_eq!(read(&target, table, b"a"), Some(b"checkpoint".to_vec()));
}

#[test]
fn snapshot_read_rejects_every_mutation_and_poison_cannot_be_prepared() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut worker = db.attach_worker().unwrap();
    let mut seed = worker.begin().unwrap();
    seed.put(table, b"exists", b"original").unwrap();
    commit(&db, seed, 2, 2);
    for mutation in 0..4 {
        let mut reader = worker.begin_snapshot_read().unwrap();
        let result = match mutation {
            0 => reader.put(table, b"exists", b"overwritten"),
            1 => reader.delete(table, b"exists"),
            2 => reader.insert(table, b"missing", b"inserted"),
            _ => reader.insert(table, b"exists", b"duplicate"),
        };
        assert!(matches!(
            result,
            Err(Error::InvalidState(_) | Error::AlreadyExists)
        ));
        assert!(matches!(
            reader.prepare(request(3)),
            Err(Error::InvalidState(_))
        ));
    }
    assert_eq!(db.applied().unwrap(), position(2));
    assert_eq!(read(&db, table, b"exists"), Some(b"original".to_vec()));
    assert_eq!(read(&db, table, b"missing"), None);
    // Reusing the worker in the ordinary mode still supports certified writes.
    let mut writer = worker.begin().unwrap();
    writer.put(table, b"missing", b"allowed").unwrap();
    commit(&db, writer, 3, 3);
    assert_eq!(read(&db, table, b"missing"), Some(b"allowed".to_vec()));
}

#[test]
fn snapshot_read_is_atomic_during_concurrent_multirow_commits() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut reader = db.attach_worker().unwrap();
    let mut seed = reader.begin().unwrap();
    seed.put(table, b"a", &0u64.to_le_bytes()).unwrap();
    seed.put(table, b"b", &0u64.to_le_bytes()).unwrap();
    commit(&db, seed, 2, 2);
    let started = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut writer = db.attach_worker().unwrap();
            started.wait();
            for index in 3..67 {
                let mut change = writer.begin().unwrap();
                let value = (index - 2u64).to_le_bytes();
                change.put(table, b"a", &value).unwrap();
                change.put(table, b"b", &value).unwrap();
                commit(&db, change, index, index);
            }
        });
        started.wait();
        for _ in 0..128 {
            let (view, captured, marker) = db.capture_read_snapshot(table, b"a").unwrap();
            let mut snapshot = reader.begin_snapshot_read().unwrap();
            snapshot.replace_read_snapshot(Some(view)).unwrap();
            let retained = snapshot.get_read_only(table, b"b").unwrap();
            assert_eq!(retained, marker);
            let version = u64::from_le_bytes(marker.unwrap().try_into().unwrap());
            assert_eq!(version, captured.index - 2);
            snapshot.replace_read_snapshot(None).unwrap();
            let a = snapshot.get(table, b"a").unwrap().unwrap();
            std::thread::yield_now();
            let b = snapshot.get_read_only(table, b"b").unwrap().unwrap();
            assert_eq!(a, b, "one native batch cannot be read partially");
            assert_eq!(snapshot.scan(table, b"", None, 3).unwrap().len(), 2);
            let mut prepared = snapshot.prepare(request(1000)).unwrap();
            prepared.certify().unwrap();
            let at = prepared.complete_read_only().unwrap();
            assert_eq!(u64::from_le_bytes(a.try_into().unwrap()), at.index - 2);
        }
    });
    assert_eq!(db.applied().unwrap(), position(66));
}

#[test]
fn snapshot_read_checks_database_health_before_prepare_and_certification() {
    for fence_after_prepare in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(directory.path(), 7, true).unwrap();
        let (table, _) = table(&db, 1, "rows");
        let mut worker = db.attach_worker().unwrap();
        let mut reader = worker.begin_snapshot_read().unwrap();
        assert_eq!(reader.get(table, b"absent").unwrap(), None);
        if fence_after_prepare {
            let mut prepared = reader.prepare(request(2)).unwrap();
            db.fence();
            assert!(matches!(prepared.certify(), Err(Error::Fenced)));
        } else {
            db.fence();
            assert!(matches!(reader.prepare(request(2)), Err(Error::Fenced)));
        }
        assert!(matches!(worker.begin_snapshot_read(), Err(Error::Fenced)));
    }
}

#[test]
fn snapshot_read_rejects_checkpoint_replacement_and_retains_old_files() {
    for install_after_prepare in [false, true] {
        let source_directory = tempfile::tempdir().unwrap();
        let target_directory = tempfile::tempdir().unwrap();
        let artifact = tempfile::tempdir().unwrap();
        let source = Database::open(source_directory.path(), 7, true).unwrap();
        let target = Database::open(target_directory.path(), 7, true).unwrap();
        let (table, catalog) = table(&source, 1, "rows");
        target.apply(position(1), &catalog).unwrap();
        on_worker(&source, |writer| {
            let mut write = writer.begin().unwrap();
            write.put(table, b"a", b"checkpoint").unwrap();
            commit(&source, write, 2, 2);
        });
        let checkpoint = artifact.path().join("snapshot");
        source.create_checkpoint(&checkpoint, position(2)).unwrap();
        let mut worker = target.attach_worker().unwrap();
        let mut old = worker.begin_snapshot_read().unwrap();
        assert_eq!(old.get_read_only(table, b"a").unwrap(), None);
        if install_after_prepare {
            let mut prepared = old.prepare(request(3)).unwrap();
            target.publish_checkpoint(&checkpoint, position(2)).unwrap();
            assert_eq!(target.reclaim_generations().unwrap(), 0);
            assert!(matches!(prepared.certify(), Err(Error::Conflict)));
        } else {
            target.publish_checkpoint(&checkpoint, position(2)).unwrap();
            assert_eq!(target.reclaim_generations().unwrap(), 0);
            assert_eq!(old.get_read_only(table, b"a").unwrap(), None);
            assert!(matches!(old.prepare(request(3)), Err(Error::Conflict)));
        }
        assert_eq!(target.reclaim_generations().unwrap(), 1);
        assert_eq!(read(&target, table, b"a"), Some(b"checkpoint".to_vec()));
    }
}

#[test]
fn scans_merge_sealed_intents_forward_reverse_and_detect_phantoms() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut writer = db.attach_worker().unwrap();
    let mut seed = writer.begin().unwrap();
    for key in [b"a", b"c", b"e"] {
        seed.put(table, key, key).unwrap();
    }
    commit(&db, seed, 2, 2);
    let mut txn = writer.begin().unwrap();
    txn.put(table, b"b", b"B").unwrap();
    txn.delete(table, b"c").unwrap();
    txn.put(table, b"d", b"D").unwrap();
    let ascending = txn.scan(table, b"b", Some(b"e"), 20).unwrap();
    assert_eq!(
        ascending,
        vec![
            (b"b".to_vec(), b"B".to_vec()),
            (b"d".to_vec(), b"D".to_vec())
        ]
    );
    let mut descending = ascending.clone();
    descending.reverse();
    assert_eq!(
        txn.reverse_scan(table, b"b", Some(b"e"), 20).unwrap(),
        descending
    );
    assert_eq!(txn.reverse_scan(table, b"", None, 1).unwrap()[0].0, b"e");
    txn.rollback();
    drop(writer);
    let mut scanner_worker = db.attach_worker().unwrap();
    let mut scanner = scanner_worker.begin().unwrap();
    assert!(scanner.scan(table, b"x", Some(b"z"), 5).unwrap().is_empty());
    on_worker(&db, |writer| {
        let mut mutation = writer.begin().unwrap();
        mutation.put(table, b"y", b"phantom").unwrap();
        commit(&db, mutation, 3, 3);
    });
    let mut prepared = scanner.prepare(request(4)).unwrap();
    assert!(matches!(prepared.certify(), Err(Error::Conflict)));
}

#[test]
fn independent_prepared_writers_pipeline_but_pending_writer_blocks_scan() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    std::thread::scope(|scope| {
        let mut owners = Vec::new();
        for (key, sequence) in [(b"a", 2), (b"b", 3)] {
            let database = Arc::clone(&db);
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
            let (resolve_tx, resolve_rx) = std::sync::mpsc::sync_channel(0);
            let (finished_tx, finished_rx) = std::sync::mpsc::sync_channel(0);
            scope.spawn(move || {
                let mut worker = database.attach_worker().unwrap();
                let mut txn = worker.begin().unwrap();
                txn.put(table, key, key).unwrap();
                let mut retained = txn.prepare(request(sequence)).unwrap();
                retained.certify().unwrap();
                retained.mark_submitted().unwrap();
                ready_tx.send(retained.take_bytes().unwrap()).unwrap();
                resolve_rx.recv().unwrap();
                retained.mark_committed().unwrap();
                retained.complete_applied().unwrap();
                finished_tx.send(()).unwrap();
            });
            owners.push((ready_rx, resolve_tx, finished_rx));
        }
        // Both owner lanes certify and retain their guards before either apply.
        let first_bytes = owners[0].0.recv().unwrap();
        let second_bytes = owners[1].0.recv().unwrap();
        let mut scanner_worker = db.attach_worker().unwrap();
        let mut scanner = scanner_worker.begin().unwrap();
        scanner.scan(table, b"", None, 100).unwrap();
        assert!(matches!(scanner.prepare(request(4)), Err(Error::Conflict)));
        // Apply runs independently of both retained owner-lane guards.
        db.apply(position(2), &first_bytes).unwrap();
        db.apply(position(3), &second_bytes).unwrap();
        // Resolve in reverse order while retaining the first attempt's guards.
        owners[1].1.send(()).unwrap();
        owners[1].2.recv().unwrap();
        owners[0].1.send(()).unwrap();
        owners[0].2.recv().unwrap();
    });
    assert_eq!(db.count(table).unwrap(), 2);
}

#[test]
fn decided_replay_dedup_outcomes_and_applied_noops_survive_reopen() {
    let leader_dir = tempfile::tempdir().unwrap();
    let follower_dir = tempfile::tempdir().unwrap();
    let leader = Database::open(leader_dir.path(), 7, true).unwrap();
    let follower = Database::open(follower_dir.path(), 7, true).unwrap();
    let (table, catalog) = table(&leader, 1, "rows");
    follower.apply(position(1), &catalog).unwrap();
    let mut worker = leader.attach_worker().unwrap();
    let mut txn = worker.begin().unwrap();
    txn.put(table, b"x", b"first").unwrap();
    txn.put(table, b"x", b"final").unwrap();
    let command = commit(&leader, txn, 2, 2);
    let decoded = Command::decode(&command).unwrap();
    let CommandBody::Transaction {
        mutations,
        count_deltas,
    } = decoded.body
    else {
        panic!("transaction")
    };
    assert_eq!(mutations.len(), 1);
    assert_eq!(count_deltas[&table], 1);
    follower.apply(position(2), &command).unwrap();
    assert!(follower.apply(position(2), &command).unwrap().duplicate);
    let duplicate = follower.apply(position(3), &command).unwrap();
    assert_eq!(duplicate.outcome.unwrap().position, position(2));
    follower.advance_applied(position(4)).unwrap();
    assert_eq!(follower.count(table).unwrap(), 1);
    drop(follower);
    let follower = Database::open(follower_dir.path(), 7, true).unwrap();
    assert_eq!(follower.applied().unwrap(), position(4));
    assert_eq!(
        follower.outcome(request(2)).unwrap().unwrap().position,
        position(2)
    );
    assert_eq!(read(&follower, table, b"x"), Some(b"final".to_vec()));
    let conflict = Command::create_table(7, request(2), "different".into())
        .unwrap()
        .encode()
        .unwrap();
    assert!(matches!(
        follower.apply(position(5), &conflict),
        Err(Error::RequestReuse)
    ));
    assert!(follower.is_fenced());
    assert_eq!(follower.applied().unwrap(), position(4));
}

#[test]
fn unknown_is_not_rollback_and_only_definite_discard_releases_reservation() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut first_worker = db.attach_worker().unwrap();
    let mut first = first_worker.begin().unwrap();
    first.put(table, b"x", b"first").unwrap();
    let mut prepared = first.prepare(request(2)).unwrap();
    prepared.certify().unwrap();
    prepared.mark_submitted().unwrap();
    prepared.mark_unknown().unwrap();
    std::thread::scope(|scope| {
        let database = Arc::clone(&db);
        let (conflict_tx, conflict_rx) = std::sync::mpsc::sync_channel(0);
        let (discard_tx, discard_rx) = std::sync::mpsc::sync_channel(0);
        let second = scope.spawn(move || {
            let mut worker = database.attach_worker().unwrap();
            let mut txn = worker.begin().unwrap();
            txn.put(table, b"x", b"second").unwrap();
            assert!(matches!(txn.prepare(request(3)), Err(Error::Conflict)));
            conflict_tx.send(()).unwrap();
            discard_rx.recv().unwrap();
            let mut txn = worker.begin().unwrap();
            txn.put(table, b"x", b"second").unwrap();
            commit(&database, txn, 3, 2);
        });
        conflict_rx.recv().unwrap();
        prepared.reject().unwrap();
        drop(prepared);
        assert!(!db.is_fenced());
        discard_tx.send(()).unwrap();
        second.join().unwrap();
    });
    assert_eq!(read(&db, table, b"x"), Some(b"second".to_vec()));
}

#[test]
fn checkpoint_staging_is_not_publication_and_old_snapshots_are_fenced() {
    let leader_dir = tempfile::tempdir().unwrap();
    let follower_dir = tempfile::tempdir().unwrap();
    let artifact = tempfile::tempdir().unwrap();
    let leader = Database::open(leader_dir.path(), 7, true).unwrap();
    let follower = Database::open(follower_dir.path(), 7, true).unwrap();
    let (table, catalog) = table(&leader, 1, "rows");
    follower.apply(position(1), &catalog).unwrap();
    let mut old_worker = follower.attach_worker().unwrap();
    let mut old = old_worker.begin().unwrap();
    assert_eq!(old.get(table, b"x").unwrap(), None);
    let owned = old.export_read_view().unwrap();
    let mut writer = leader.attach_worker().unwrap();
    let mut txn = writer.begin().unwrap();
    txn.put(table, b"x", b"checkpoint").unwrap();
    commit(&leader, txn, 2, 2);
    let path = artifact.path().join("checkpoint");
    leader.create_checkpoint(&path, position(2)).unwrap();
    follower.validate_checkpoint(&path, position(2)).unwrap();
    assert_eq!(follower.applied().unwrap(), position(1));
    // The host would fsync snapshot authority between these calls.
    follower.publish_checkpoint(&path, position(2)).unwrap();
    assert!(
        matches!(
            Database::open(follower_dir.path(), 7, true),
            Err(Error::Storage(_))
        ),
        "the logical DB remains exclusively owned across generation replacement"
    );
    assert_eq!(
        follower.reclaim_generations().unwrap(),
        0,
        "an old native snapshot must retain its generation files"
    );
    assert_eq!(old.get(table, b"x").unwrap(), None);
    assert!(matches!(old.prepare(request(8)), Err(Error::Conflict)));
    drop(old_worker);
    assert!(matches!(owned.check_lifetime(), Err(Error::Conflict)));
    assert!(matches!(owned.get(table, b"x"), Err(Error::Conflict)));
    assert_eq!(follower.reclaim_generations().unwrap(), 0);
    drop(owned);
    assert_eq!(
        follower.reclaim_generations().unwrap(),
        1,
        "the unselected generation becomes reclaimable after its final lease"
    );
    assert_eq!(read(&follower, table, b"x"), Some(b"checkpoint".to_vec()));
    follower.publish_checkpoint(&path, position(2)).unwrap();
    drop(follower);
    let follower = Database::open(follower_dir.path(), 7, true).unwrap();
    follower.publish_checkpoint(&path, position(2)).unwrap();
    assert_eq!(follower.applied().unwrap(), position(2));
}

#[test]
fn durable_tombstone_generation_exhaustion_is_checked_not_wrapped() {
    use mako_rocksdb_store::BlobOp;
    use mako_rocksdb_store::{Durability, RocksBlobs};
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    drop(db);
    let raw = RocksBlobs::open_existing_strict(directory.path(), Durability::Sync).unwrap();
    let mut key = vec![0, 6];
    key.extend_from_slice(&table.to_be_bytes());
    key.extend_from_slice(b"spent");
    raw.write_families(&[(
        sto_rocksdb::METADATA_COLUMN_FAMILY,
        BlobOp::Put {
            key: &key,
            val: &u64::MAX.to_be_bytes(),
        },
    )])
    .unwrap();
    drop(raw);
    let db = Database::open(directory.path(), 7, true).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut txn = worker.begin().unwrap();
    txn.put(table, b"spent", b"never").unwrap();
    assert!(matches!(
        txn.prepare(request(2)),
        Err(Error::VersionExhausted)
    ));
    assert_eq!(db.count(table).unwrap(), 0);
    assert_eq!(db.applied().unwrap(), position(1));
}

#[cfg(feature = "test-hooks")]
#[test]
fn ambiguous_real_atomic_batch_fences_then_recovers_without_double_effects() {
    use sto_rocksdb::ApplyFault;
    for fault in [ApplyFault::BeforeBatch, ApplyFault::AfterBatch] {
        let leader_dir = tempfile::tempdir().unwrap();
        let replica_dir = tempfile::tempdir().unwrap();
        let leader = Database::open(leader_dir.path(), 7, true).unwrap();
        let replica = Database::open(replica_dir.path(), 7, true).unwrap();
        let (table, catalog) = table(&leader, 1, "rows");
        replica.apply(position(1), &catalog).unwrap();
        let mut worker = leader.attach_worker().unwrap();
        let mut txn = worker.begin().unwrap();
        txn.put(table, b"x", b"durable").unwrap();
        let bytes = commit(&leader, txn, 2, 2);
        replica.inject_apply_fault(fault);
        assert!(matches!(
            replica.apply(position(2), &bytes),
            Err(Error::Storage(_))
        ));
        assert!(replica.is_fenced());
        assert!(replica.attach_worker().is_err());
        drop(replica);
        let replica = Database::open(replica_dir.path(), 7, true).unwrap();
        replica.apply(position(2), &bytes).unwrap();
        assert_eq!(replica.count(table).unwrap(), 1);
        assert_eq!(read(&replica, table, b"x"), Some(b"durable".to_vec()));
    }
}

#[test]
fn install_recovers_staging_and_durable_selector_cutpoints() {
    use std::io::Write;
    let leader_dir = tempfile::tempdir().unwrap();
    let replica_dir = tempfile::tempdir().unwrap();
    let artifacts = tempfile::tempdir().unwrap();
    let leader = Database::open(leader_dir.path(), 7, true).unwrap();
    let replica = Database::open(replica_dir.path(), 7, true).unwrap();
    let (table, catalog) = table(&leader, 1, "rows");
    replica.apply(position(1), &catalog).unwrap();
    let mut worker = leader.attach_worker().unwrap();
    let mut txn = worker.begin().unwrap();
    txn.put(table, b"x", b"installed").unwrap();
    commit(&leader, txn, 2, 2);
    let checkpoint = artifacts.path().join("snapshot");
    leader.create_checkpoint(&checkpoint, position(2)).unwrap();
    let partial = sto_rocksdb::control_path(replica_dir.path()).join("staging-2-3");
    std::fs::create_dir(&partial).unwrap();
    std::fs::write(partial.join("torn-copy"), b"incomplete").unwrap();
    replica
        .validate_checkpoint(&checkpoint, position(2))
        .unwrap();
    drop(replica);
    // A crash after staging cannot change the authoritative selected DB.
    let replica = Database::open(replica_dir.path(), 7, true).unwrap();
    assert_eq!(replica.applied().unwrap(), position(1));
    let mut selector =
        std::fs::File::create(sto_rocksdb::control_path(replica_dir.path()).join("CURRENT-next"))
            .unwrap();
    selector.write_all(b"install-2-3").unwrap();
    selector.sync_all().unwrap();
    std::fs::rename(
        sto_rocksdb::control_path(replica_dir.path()).join("CURRENT-next"),
        sto_rocksdb::control_path(replica_dir.path()).join("CURRENT"),
    )
    .unwrap();
    std::fs::File::open(replica_dir.path())
        .unwrap()
        .sync_all()
        .unwrap();
    // Simulate the next cutpoint: durable authority/selector published, but the
    // process died before its in-memory RocksDB handle swap.
    assert_eq!(replica.applied().unwrap(), position(1));
    drop(replica);
    let replica = Database::open(replica_dir.path(), 7, true).unwrap();
    replica
        .publish_checkpoint(&checkpoint, position(2))
        .unwrap();
    assert_eq!(read(&replica, table, b"x"), Some(b"installed".to_vec()));
}

#[cfg(feature = "test-hooks")]
#[test]
fn native_checkpoint_larger_than_sixty_four_mebibytes_installs() {
    let leader_dir = tempfile::tempdir().unwrap();
    let replica_dir = tempfile::tempdir().unwrap();
    let artifacts = tempfile::tempdir().unwrap();
    let leader = Database::open(leader_dir.path(), 7, true).unwrap();
    let (table, _) = table(&leader, 1, "large");
    let mut worker = leader.attach_worker().unwrap();
    // Deterministic incompressible data ensures the actual native checkpoint,
    // not merely the logical row lengths, exceeds the historical RPC cap.
    let mut value = vec![0u8; 8 * 1024 * 1024];
    let mut state = 0x6a09_e667_f3bc_c909u64;
    for index in 2u64..=10 {
        for chunk in value.chunks_exact_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&state.to_le_bytes());
        }
        let mut txn = worker.begin().unwrap();
        txn.put(table, &index.to_be_bytes(), &value).unwrap();
        commit(&leader, txn, index, index);
    }
    let checkpoint = artifacts.path().join("large");
    leader.create_checkpoint(&checkpoint, position(10)).unwrap();
    let bytes: u64 = std::fs::read_dir(&checkpoint)
        .unwrap()
        .map(|entry| {
            let metadata = entry.unwrap().metadata().unwrap();
            if metadata.is_file() {
                metadata.len()
            } else {
                0
            }
        })
        .sum();
    assert!(
        bytes > 64 * 1024 * 1024,
        "native checkpoint must exercise the size boundary"
    );
    let replica = Database::open(replica_dir.path(), 7, true).unwrap();
    replica
        .validate_checkpoint(&checkpoint, position(10))
        .unwrap();
    replica
        .publish_checkpoint(&checkpoint, position(10))
        .unwrap();
    assert_eq!(replica.count(table).unwrap(), 9);
    assert_eq!(read(&replica, table, &10u64.to_be_bytes()), Some(value));
}

#[test]
fn delayed_owner_completion_cannot_regress_newer_replica_publication() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "rows");
    let mut writer = db.attach_worker().unwrap();
    let mut txn = writer.begin().unwrap();
    txn.put(table, b"x", b"first").unwrap();
    let mut retained = txn.prepare(request(2)).unwrap();
    retained.certify().unwrap();
    retained.mark_submitted().unwrap();
    retained.mark_committed().unwrap();
    let bytes = retained.take_bytes().unwrap();
    db.apply(position(2), &bytes).unwrap();

    // A newly elected leader may have decided the successor while this old
    // owning lane has not yet processed its own successful-apply notification.
    let mut successor = Command::decode(&bytes).unwrap();
    successor.request = request(3);
    let CommandBody::Transaction {
        mutations,
        count_deltas,
    } = &mut successor.body
    else {
        panic!("transaction command");
    };
    mutations[0].generation += 1;
    mutations[0].was_present = true;
    mutations[0].value = Some(b"successor".to_vec());
    count_deltas.clear();
    db.apply(position(3), &successor.encode().unwrap()).unwrap();
    std::thread::scope(|scope| {
        let database = Arc::clone(&db);
        let (observed_tx, observed_rx) = std::sync::mpsc::sync_channel(0);
        let (published_tx, published_rx) = std::sync::mpsc::sync_channel(0);
        let reader = scope.spawn(move || {
            let mut worker = database.attach_worker().unwrap();
            let mut txn = worker.begin().unwrap();
            assert_eq!(txn.get(table, b"x").unwrap(), Some(b"successor".to_vec()));
            observed_tx.send(()).unwrap();
            published_rx.recv().unwrap();
            // Retain the same canonical target across delayed publication;
            // rehydrating from disk would conceal a regressing version store.
            let mut retained = txn.prepare(request(4)).unwrap();
            retained.certify().unwrap();
            retained.complete_read_only().unwrap();
        });
        observed_rx.recv().unwrap();
        retained.complete_applied().unwrap();
        drop(retained);
        published_tx.send(()).unwrap();
        reader.join().unwrap();
    });
    assert_eq!(db.count(table).unwrap(), 1);
}

#[test]
fn durability_identity_survives_reopen_and_checkpoint_install() {
    for sync_writes in [true, false] {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let wrong_dir = tempfile::tempdir().unwrap();
        let artifacts = tempfile::tempdir().unwrap();
        let source = Database::open(source_dir.path(), 7, sync_writes).unwrap();
        let (table, _) = table(&source, 1, "rows");
        on_worker(&source, |worker| {
            let mut txn = worker.begin().unwrap();
            txn.put(table, b"x", b"before").unwrap();
            commit(&source, txn, 2, 2);
        });
        let checkpoint = artifacts.path().join("snapshot");
        source.create_checkpoint(&checkpoint, position(2)).unwrap();
        drop(source);
        assert!(Database::open(source_dir.path(), 7, !sync_writes).is_err());
        let source = Database::open(source_dir.path(), 7, sync_writes).unwrap();
        assert_eq!(read(&source, table, b"x"), Some(b"before".to_vec()));
        let wrong = Database::open(wrong_dir.path(), 7, !sync_writes).unwrap();
        assert!(wrong.validate_checkpoint(&checkpoint, position(2)).is_err());
        assert_eq!(wrong.applied().unwrap(), Position::default());
        let target = Database::open(target_dir.path(), 7, sync_writes).unwrap();
        target
            .validate_checkpoint(&checkpoint, position(2))
            .unwrap();
        target.publish_checkpoint(&checkpoint, position(2)).unwrap();
        on_worker(&target, |worker| {
            let mut txn = worker.begin().unwrap();
            txn.put(table, b"x", b"after").unwrap();
            commit(&target, txn, 3, 3);
        });
        drop(target);
        assert!(Database::open(target_dir.path(), 7, !sync_writes).is_err());
        let target = Database::open(target_dir.path(), 7, sync_writes).unwrap();
        assert_eq!(target.applied().unwrap(), position(3));
        assert_eq!(read(&target, table, b"x"), Some(b"after".to_vec()));
    }
}

#[test]
fn streaming_read_only_scans_bound_storage_and_validate_phantoms() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "streamed");
    let mut worker = db.attach_worker().unwrap();
    let value = vec![7u8; sto_rocksdb::MAX_COMMAND_BYTES / 4 + 1];
    for index in 0..4u8 {
        let mut txn = worker.begin().unwrap();
        txn.put(table, &[index], &value).unwrap();
        commit(&db, txn, u64::from(index) + 2, u64::from(index) + 2);
    }
    // The visited values exceed the materialized scan's byte cap, but the
    // callback retains only counters and borrows one RocksDB record at a time.
    let mut txn = worker.begin().unwrap();
    let mut count = 0;
    let mut bytes = 0;
    txn.visit_read_only(table, b"", None, false, |key, value| {
        assert_eq!(key, &[count]);
        assert_eq!(value.first(), Some(&7));
        count += 1;
        bytes += value.len();
        true
    })
    .unwrap();
    assert_eq!(count, 4);
    assert_eq!(bytes, 4 * value.len());
    assert!(bytes > sto_rocksdb::MAX_COMMAND_BYTES);
    let mut visited = Vec::new();
    txn.visit_read_only(table, &[1], Some(&[3]), false, |key, _| {
        visited.push(key.to_vec());
        false
    })
    .unwrap();
    assert_eq!(visited, vec![vec![1]]);
    visited.clear();
    txn.visit_read_only(table, &[1], Some(&[3]), true, |key, _| {
        visited.push(key.to_vec());
        true
    })
    .unwrap();
    assert_eq!(visited, vec![vec![2], vec![1]]);
    let mut prepared = txn.prepare(request(6)).unwrap();
    assert!(prepared.is_read_only());
    prepared.certify().unwrap();
    prepared.complete_read_only().unwrap();
    drop(prepared);

    let mut txn = worker.begin().unwrap();
    txn.visit_read_only(table, b"x", Some(b"z"), false, |_, _| panic!("empty range"))
        .unwrap();
    on_worker(&db, |worker| {
        let mut mutation = worker.begin().unwrap();
        mutation.put(table, b"y", b"phantom").unwrap();
        commit(&db, mutation, 7, 6);
    });
    let mut prepared = txn.prepare(request(8)).unwrap();
    assert!(matches!(prepared.certify(), Err(Error::Conflict)));
    drop(prepared);

    let mut txn = worker.begin().unwrap();
    txn.put(table, b"staged", b"value").unwrap();
    assert!(matches!(
        txn.visit_read_only(table, b"", None, false, |_, _| true),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        txn.prepare(request(9)),
        Err(Error::InvalidState(_))
    ));
}

#[test]
fn snapshot_point_reads_release_values_and_certify_missing_keys() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(directory.path(), 7, true).unwrap();
    let (table, _) = table(&db, 1, "snapshot_points");
    let mut worker = db.attach_worker().unwrap();
    let value = vec![9; 9 * 1024 * 1024];
    for index in 0..4u8 {
        let mut txn = worker.begin().unwrap();
        txn.put(table, &[index], &value).unwrap();
        commit(&db, txn, u64::from(index) + 2, u64::from(index) + 2);
    }
    let mut txn = worker.begin().unwrap();
    for index in 0..4u8 {
        assert_eq!(txn.get_read_only(table, &[index]).unwrap().unwrap(), value);
    }
    assert!(txn.get_read_only(table, b"missing").unwrap().is_none());
    let mut prepared = txn.prepare(request(6)).unwrap();
    assert!(prepared.is_read_only());
    prepared.certify().unwrap();
    prepared.complete_read_only().unwrap();
    drop(prepared);
    let mut txn = worker.begin().unwrap();
    assert!(txn.get_read_only(table, b"missing").unwrap().is_none());
    on_worker(&db, |worker| {
        let mut writer = worker.begin().unwrap();
        writer.put(table, b"missing", b"new").unwrap();
        commit(&db, writer, 7, 6);
    });
    assert!(txn.get_read_only(table, b"missing").unwrap().is_none());
    let mut prepared = txn.prepare(request(8)).unwrap();
    assert!(matches!(prepared.certify(), Err(Error::Conflict)));
    drop(prepared);
    let mut txn = worker.begin().unwrap();
    txn.put(table, b"staged", b"write").unwrap();
    assert!(matches!(
        txn.get_read_only(table, &[0]),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        txn.prepare(request(9)),
        Err(Error::InvalidState(_))
    ));
}
