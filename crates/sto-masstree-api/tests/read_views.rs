#![cfg(mtree_native_integration)]
use sto_masstree_api::native::*;

#[test]
fn independent_captures_do_not_attach_another_worker_on_the_calling_thread() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let original = tx.export_read_view().unwrap();
    tx.mutate(&table, 1, Mutation::Put, b"private", b"hidden", false)
        .unwrap();
    let fresh = db.capture_read_view().unwrap();
    assert_eq!(fresh.get(&table, b"private").unwrap().value, None);
    assert_eq!(original.get(&table, b"private").unwrap().value, None);
    assert_eq!(
        tx.get(&table, b"private").unwrap().value.as_deref(),
        Some(b"hidden".as_slice())
    );
    tx.finish(false).unwrap();
    drop(worker);
    fresh.check_lifetime().unwrap();
    original.check_lifetime().unwrap();
    db.fence();
    assert!(fresh.check_lifetime().is_err());
    assert!(db.capture_read_view().is_err());
}

#[test]
fn independent_capture_capacity_failure_releases_its_pin_without_poisoning_the_participant() {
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
        let error = db
            .capture_read_view()
            .err()
            .expect("no spare read-lane worker");
        assert_eq!(error.kind, ErrorKind::Capacity);
        // Exhausting retained pins would report a different native capacity
        // error. Every failed lane creation must release its tentative pin.
        assert_eq!(error.message, "Native(ThreadLimit)");
    }
    assert_eq!(tx.check_read_view().unwrap(), before);
    assert_eq!(tx.get(&table, b"missing").unwrap().value, None);
    tx.finish(false).unwrap();
    // Native thread registrations are permanent. Reuse the existing worker
    // to verify that the view budget remains available after the refusals.
    let mut fresh = worker.begin_participant(0).unwrap();
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.check_read_view().unwrap(), before);
    assert_eq!(fresh.get(&table, b"missing").unwrap().value, None);
    fresh.finish(false).unwrap();
}

#[test]
fn export_worker_capacity_refusal_keeps_the_original_participant_usable() {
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
    for _ in 0..3 {
        let error = match tx.export_read_view() {
            Err(error) => error,
            Ok(_) => panic!("one native worker slot cannot own an export lane"),
        };
        assert_eq!(error.kind, ErrorKind::Capacity);
        assert_eq!(tx.check_read_view().unwrap(), before);
        assert_eq!(tx.get(&table, b"missing").unwrap().value, None);
    }
    tx.seal_read_view().unwrap();
    tx.lock().unwrap();
    let time = tx.timestamp().unwrap();
    tx.validate().unwrap();
    tx.install(time).unwrap();
    assert_eq!(tx.finish(true).unwrap().disposition, 1);
}

#[test]
fn captures_do_not_replace_prior_access_and_sealing_cannot_hide_writes() {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    assert_eq!(tx.get(&table, b"missing").unwrap().value, None);
    assert_eq!(
        tx.capture_read_view().unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    tx.finish(false).unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.mutate(&table, 1, Mutation::Put, b"private", b"value", false)
        .unwrap();
    assert_eq!(
        tx.capture_read_view().unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(tx.seal_read_view().unwrap_err().kind, ErrorKind::InvalidUse);
    tx.finish(false).unwrap();
    assert_eq!(view.get(&table, b"private").unwrap().value, None);
    let mut tx = worker.begin_participant(0).unwrap();
    tx.capture_read_view().unwrap();
    tx.seal_read_view().unwrap();
    assert!(tx.export_read_view().is_err());
    assert_eq!(
        tx.get(&table, b"missing").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    tx.lock().unwrap();
    let time = tx.timestamp().unwrap();
    tx.validate().unwrap();
    assert!(tx.capture_read_view().is_err());
    tx.install(time).unwrap();
    tx.finish(true).unwrap();
}
