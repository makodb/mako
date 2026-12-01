use std::sync::Arc;
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_rocksdb::{
    distributed::{Batch, Prefix, Row},
    Command, Database, Error, Position, RequestId,
};

fn request(sequence: u64) -> RequestId {
    RequestId {
        client: 7,
        sequence,
    }
}
fn position(index: u64) -> Position {
    Position { index, term: 1 }
}
fn prefix(index: u64) -> Prefix {
    Prefix {
        position: position(index),
        fingerprint: [index as u8; 32],
    }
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
fn fixture(distributed: bool) -> (tempfile::TempDir, Arc<Database>) {
    let dir = tempfile::tempdir().unwrap();
    let db = if distributed {
        Database::open_distributed(dir.path().join("db"), 7, true)
    } else {
        Database::open(dir.path().join("db"), 7, true)
    }
    .unwrap();
    if distributed {
        db.distributed_table(1).unwrap();
        db.distributed_table(2).unwrap();
    } else {
        let bytes = Command::create_table(7, request(1), "rows".into())
            .unwrap()
            .encode()
            .unwrap();
        db.apply(position(1), &bytes).unwrap();
    }
    (dir, db)
}

#[test]
fn distributed_publications_keep_other_catalogs_current_and_old_data_immutable() {
    let (_dir, db) = fixture(true);
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"old"), 10)], &vec![])
        .unwrap();
    let pin = db.capture_catalog_pin(1, b"a/").unwrap();
    let view = db.capture_read_view().unwrap();
    assert!(pin.belongs_to(&db));
    assert_eq!(pin.table(), 1);
    assert_eq!(pin.prefix(), b"a/");
    db.apply_distributed(
        None,
        &[
            row(1, b"b/key", Some(b"other prefix"), 20),
            row(2, b"a/key", Some(b"other table"), 20),
        ],
        &vec![],
    )
    .unwrap();
    assert!(pin.facts().unwrap().is_current());
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"new"), 30)], &vec![])
        .unwrap();
    assert_eq!(pin.facts().unwrap().current, 1);
    assert_eq!(
        view.get(1, b"a/key").unwrap().value.as_deref(),
        Some(b"old".as_slice())
    );
    assert!(!pin.facts().unwrap().is_current());
}

#[test]
fn native_prepared_locks_predating_capture_remain_visible_until_physical_cleanup() {
    let (_dir, db) = fixture(true);
    let unrelated = db.capture_catalog_pin(1, b"b/").unwrap();
    let (ready, status) = std::sync::mpsc::sync_channel(0);
    let (resume, command) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let writer_db = db.clone();
        let writer = scope.spawn(move || {
            let mut worker = writer_db.attach_worker().unwrap();
            let mut tx = worker.begin().unwrap();
            tx.put(1, b"a/key", b"new").unwrap();
            let mut prepared = tx.prepare(request(2)).unwrap();
            prepared.certify().unwrap();
            ready.send(()).unwrap();
            command.recv().unwrap();
            writer_db
                .apply_distributed(None, &[row(1, b"a/key", Some(b"new"), 10)], &vec![])
                .unwrap();
            ready.send(()).unwrap();
            command.recv().unwrap();
            prepared.complete_distributed(time(10)).unwrap();
        });
        status.recv().unwrap();
        let pin = db.capture_catalog_pin(1, b"a/").unwrap();
        let physical = db.capture_read_view().unwrap();
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert!(!pin.facts().unwrap().is_current());
        assert!(unrelated.facts().unwrap().is_current());
        resume.send(()).unwrap();
        status.recv().unwrap();
        assert_eq!(pin.facts().unwrap().current, 1);
        assert_eq!(pin.facts().unwrap().writers, 1);
        assert_eq!(physical.get(1, b"a/key").unwrap().value, None);
        let installed = db.capture_catalog_pin(1, b"a/").unwrap();
        assert!(!installed.facts().unwrap().is_current());
        resume.send(()).unwrap();
        writer.join().unwrap();
        assert!(installed.facts().unwrap().is_current());
        assert_eq!(pin.facts().unwrap().current, 1);
        assert_eq!(pin.facts().unwrap().writers, 0);
        assert!(unrelated.facts().unwrap().is_current());
    });
}

#[test]
fn standalone_batch_counts_versions_once_and_duplicate_requests_publish_nothing() {
    let (_dir, db) = fixture(false);
    let pin = db.capture_catalog_pin(1, b"a/").unwrap();
    let other = db.capture_catalog_pin(1, b"b/").unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/one", b"one").unwrap();
    tx.put(1, b"a/two", b"two").unwrap();
    let mut prepared = tx.prepare(request(2)).unwrap();
    prepared.certify().unwrap();
    assert_eq!(pin.facts().unwrap().writers, 2);
    prepared.mark_submitted().unwrap();
    let bytes = prepared.take_bytes().unwrap();
    prepared.mark_committed().unwrap();
    db.apply(position(2), &bytes).unwrap();
    assert_eq!(pin.facts().unwrap().current, 2);
    assert_eq!(pin.facts().unwrap().writers, 2);
    prepared.complete_applied().unwrap();
    drop(prepared);
    assert_eq!(pin.facts().unwrap().current, 2);
    assert_eq!(pin.facts().unwrap().writers, 0);
    assert!(db.apply(position(3), &bytes).unwrap().duplicate);
    assert_eq!(pin.facts().unwrap().current, 2);
    assert!(other.facts().unwrap().is_current());
}

#[test]
fn coalesced_repeated_keys_tombstones_and_replay_count_only_current_row_publications() {
    let (_dir, db) = fixture(true);
    let pin = db.capture_catalog_pin(1, b"a/").unwrap();
    let other = db.capture_catalog_pin(1, b"b/").unwrap();
    let prefixes = [prefix(1), prefix(2), prefix(3)];
    let metadata = vec![];
    let rows = [
        vec![row(1, b"a/key", Some(b"first"), 10)],
        vec![row(1, b"a/key", Some(b"second"), 20)],
        vec![
            row(1, b"a/key", None, 30),
            row(1, b"b/key", Some(b"other"), 30),
        ],
    ];
    let batches: Vec<_> = (0..3)
        .map(|i| Batch {
            prefix: &prefixes[i],
            rows: &rows[i],
            metadata: &metadata,
        })
        .collect();
    db.apply_distributed_batch(&batches).unwrap();
    assert_eq!(pin.facts().unwrap().current, 3);
    assert_eq!(other.facts().unwrap().current, 1);
    db.apply_distributed_batch(&batches).unwrap();
    assert_eq!(pin.facts().unwrap().current, 3);
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"second"), 20)], &metadata)
        .unwrap();
    db.apply_distributed(None, &[row(1, b"a/key", None, 30)], &metadata)
        .unwrap();
    db.apply_distributed(
        Some(&prefix(4)),
        &[],
        &vec![(b"decision".to_vec(), b"read only".to_vec())],
    )
    .unwrap();
    assert_eq!(pin.facts().unwrap().current, 3);
    assert_eq!(
        db.capture_read_view()
            .unwrap()
            .get(1, b"a/key")
            .unwrap()
            .value,
        None
    );
}

#[test]
fn definite_rejection_releases_old_locks_but_unknown_abandonment_fences_pins() {
    let (_dir, db) = fixture(false);
    let pin = db.capture_catalog_pin(1, b"a/").unwrap();
    let other = db.capture_catalog_pin(1, b"b/").unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/key", b"one").unwrap();
    let mut prepared = tx.prepare(request(2)).unwrap();
    prepared.certify().unwrap();
    prepared.mark_submitted().unwrap();
    prepared.mark_unknown().unwrap();
    assert_eq!(pin.facts().unwrap().writers, 1);
    assert!(other.facts().unwrap().is_current());
    prepared.reject().unwrap();
    drop(prepared);
    assert!(pin.facts().unwrap().is_current());
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/key", b"two").unwrap();
    let mut prepared = tx.prepare(request(3)).unwrap();
    prepared.certify().unwrap();
    prepared.mark_submitted().unwrap();
    prepared.mark_unknown().unwrap();
    drop(prepared);
    for pin in [&pin, &other] {
        assert!(matches!(pin.facts(), Err(Error::Fenced)));
    }
    assert!(db.is_fenced());
    assert!(db.capture_catalog_pin(1, b"a/").is_err());
}

#[test]
fn checkpoint_replacement_invalidates_old_pins_and_new_capture_uses_new_epoch() {
    let (dir, db) = fixture(true);
    let (_donor_dir, donor) = fixture(true);
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"old"), 10)], &vec![])
        .unwrap();
    let old = db.capture_catalog_pin(1, b"a/").unwrap();
    donor
        .apply_distributed(
            Some(&prefix(1)),
            &[row(1, b"a/key", Some(b"replacement"), 20)],
            &vec![],
        )
        .unwrap();
    let checkpoint = dir.path().join("checkpoint");
    donor.create_checkpoint(&checkpoint, position(1)).unwrap();
    db.publish_checkpoint(&checkpoint, position(1)).unwrap();
    assert!(matches!(old.facts(), Err(Error::Conflict)));
    let new = db.capture_catalog_pin(1, b"a/").unwrap();
    assert!(new.facts().unwrap().is_current());
    assert!(!new.belongs_to(&donor));
    assert_eq!(
        db.capture_read_view()
            .unwrap()
            .get(1, b"a/key")
            .unwrap()
            .value
            .as_deref(),
        Some(b"replacement".as_slice())
    );
    db.apply_distributed(None, &[row(1, b"a/key", None, 30)], &vec![])
        .unwrap();
    assert!(!new.facts().unwrap().is_current());
    assert!(matches!(old.facts(), Err(Error::Conflict)));
}

#[test]
fn pin_limits_leave_old_markers_and_native_batch_publication_usable() {
    let (_dir, db) = fixture(true);
    assert!(matches!(
        db.capture_catalog_pin(99, b"a/"),
        Err(Error::UnknownTable(99))
    ));
    assert!(matches!(
        db.capture_catalog_pin(1, &vec![0; sto_rocksdb::MAX_KEY_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    let mut pins: Vec<_> = (0..sto_core::catalog::MAX_PINS)
        .map(|_| db.capture_catalog_pin(1, b"a/").unwrap())
        .collect();
    let clone = pins[0].clone();
    assert!(matches!(
        db.capture_catalog_pin(1, b"a/"),
        Err(Error::TooLarge)
    ));
    db.apply_distributed(None, &[row(1, b"a/key", Some(b"new"), 10)], &vec![])
        .unwrap();
    for pin in &pins {
        assert_eq!(pin.facts().unwrap().current, 1);
    }
    pins.pop();
    assert!(db
        .capture_catalog_pin(1, b"a/")
        .unwrap()
        .facts()
        .unwrap()
        .is_current());
    assert!(!clone.facts().unwrap().is_current());
}

#[test]
fn failed_native_lock_acquisition_does_not_leave_catalog_writer_metadata() {
    let (_dir, db) = fixture(false);
    let pin = db.capture_catalog_pin(1, b"a/").unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.put(1, b"a/key", b"held").unwrap();
    let prepared = tx.prepare(request(2)).unwrap();
    assert_eq!(pin.facts().unwrap().writers, 1);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut worker = db.attach_worker().unwrap();
                let mut tx = worker.begin().unwrap();
                tx.put(1, b"a/key", b"contender").unwrap();
                assert!(matches!(tx.prepare(request(3)), Err(Error::Conflict)));
            })
            .join()
            .unwrap();
    });
    assert_eq!(pin.facts().unwrap().writers, 1);
    drop(prepared);
    assert!(pin.facts().unwrap().is_current());
    assert!(!db.is_fenced());
}

#[test]
#[cfg(feature = "test-hooks")]
fn native_batch_faults_fence_catalog_markers_for_both_application_paths() {
    use sto_rocksdb::{ApplyFault, CommandBody, Mutation};
    for distributed in [false, true] {
        for fault in [ApplyFault::BeforeBatch, ApplyFault::AfterBatch] {
            let (_dir, db) = fixture(distributed);
            let pin = db.capture_catalog_pin(1, b"a/").unwrap();
            let other = db.capture_catalog_pin(1, b"b/").unwrap();
            db.inject_apply_fault(fault);
            if distributed {
                assert!(db
                    .apply_distributed(None, &[row(1, b"a/key", Some(b"new"), 10)], &vec![])
                    .is_err());
            } else {
                let command = Command {
                    group: 7,
                    request: request(2),
                    body: CommandBody::Transaction {
                        mutations: vec![Mutation {
                            table: 1,
                            key: b"a/key".to_vec(),
                            value: Some(b"new".to_vec()),
                            generation: 1,
                            was_present: false,
                        }],
                        count_deltas: [(1, 1)].into_iter().collect(),
                    },
                }
                .encode()
                .unwrap();
                assert!(db.apply(position(2), &command).is_err());
            }
            for pin in [&pin, &other] {
                assert!(matches!(pin.facts(), Err(Error::Fenced)));
            }
            assert!(db.capture_catalog_pin(1, b"a/").is_err());
            assert!(db.is_fenced());
        }
    }
}
