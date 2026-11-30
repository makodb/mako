#![cfg(mtree_native_integration)]
use sto_masstree_api::native::*;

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
