use std::{ops::Bound::*, sync::Arc, time::Duration};
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_rocksdb::CatalogWriterAdmission as Admission;
use sto_rocksdb::{
    distributed::Row, CatalogAdmission::*, CatalogAlias, Command, CommandBody, Database, Error,
    Prepared, RequestId, Transaction, Worker,
};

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
fn request(sequence: u64) -> RequestId {
    RequestId {
        client: 7,
        sequence,
    }
}
fn put(db: &Database, table: u64, key: &[u8], value: Option<&[u8]>, physical: u64) {
    db.apply_distributed(
        None,
        &[Row {
            table,
            key: key.to_vec(),
            value: value.map(Vec::from),
            commit_time: time(physical),
        }],
        &vec![],
    )
    .unwrap();
}
fn bind(tx: &mut Transaction<'_>, db: &Arc<Database>, table: u64, prefix: &[u8]) -> CatalogAlias {
    tx.bind_catalog_view(db.capture_catalog_read_view(table, prefix).unwrap())
        .unwrap()
}
fn install(db: &Database, prepared: &mut Prepared<'_>, physical: u64) -> Vec<Row> {
    let CommandBody::Transaction { mutations, .. } =
        Command::decode(prepared.bytes().unwrap()).unwrap().body
    else {
        panic!("expected sealed transaction rows");
    };
    let rows: Vec<_> = mutations
        .into_iter()
        .map(|mutation| Row {
            table: mutation.table,
            key: mutation.key,
            value: mutation.value,
            commit_time: time(physical),
        })
        .collect();
    db.apply_distributed(None, &rows, &vec![]).unwrap();
    prepared.complete_distributed(time(physical)).unwrap();
    rows
}
fn commit(db: &Database, tx: Transaction<'_>, physical: u64) -> Vec<Row> {
    let mut prepared = tx.prepare(request(physical)).unwrap();
    prepared.certify().unwrap();
    install(db, &mut prepared, physical)
}
fn on_worker<R: Send>(db: &Arc<Database>, f: impl FnOnce(&mut Worker) -> R + Send) -> R {
    std::thread::scope(|scope| {
        scope
            .spawn(|| f(&mut db.attach_worker().unwrap()))
            .join()
            .unwrap()
    })
}
fn refuses_commit(tx: Transaction<'_>) {
    match tx.prepare(request(1000)) {
        Err(Error::Conflict) => (),
        Ok(mut prepared) => assert!(matches!(prepared.certify(), Err(Error::Conflict))),
        Err(error) => panic!("expected conflict, got {error}"),
    }
}

#[test]
fn tentative_writer_is_read_only_and_exact_confirmation_enables_original_intents() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_scan(&a, Included(b"a/"), Excluded(b"a0"), false, 8)
        .unwrap();
    assert_eq!(tx.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert!(a.is_writer_pending() && !a.is_writable());
    assert_eq!(tx.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert_eq!(tx.adopt_catalog_writer(&a).unwrap(), WriterBusy);
    assert!(tx.catalog_put(&a, b"a/key", b"bad").is_err());
    assert!(tx.put(1, b"a/key", b"bad").is_err());
    assert!(matches!(
        tx.insert(1, b"a/key", b"bad"),
        Err(Error::InvalidState(_))
    ));
    assert!(tx.delete(1, b"a/key").is_err());
    assert_eq!(
        tx.catalog_get(&a, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    assert!(tx.confirm_catalog_writer(&a, 2).is_err());
    tx.confirm_catalog_writer(&a, 1).unwrap();
    tx.confirm_catalog_writer(&a, 1).unwrap();
    assert!(a.is_writable() && !a.is_writer_pending());
    assert_eq!(
        tx.stage_catalog_writer(&a, 2).unwrap(),
        Admission::AlreadyWritable
    );
    assert!(tx.cancel_catalog_writer(&a, 1).is_err());
    tx.catalog_put(&a, b"a/key", b"new").unwrap();
    assert_eq!(commit(&db, tx, 20)[0].value, Some(b"new".to_vec()));
}

#[test]
fn pending_alias_blocks_prepare_even_without_rows_or_scans() {
    let (_dir, db) = fixture();
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    refuses_commit(tx);
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    tx.stage_catalog_writer(&a, 1).unwrap();
    assert!(matches!(
        tx.release_read_view(),
        Err(Error::InvalidState(_))
    ));
}

#[test]
fn canceling_partial_adoption_preserves_old_aliases_and_allows_a_fresh_writer() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    let b = bind(&mut tx, &db, 1, b"b/");
    tx.catalog_get(&a, b"a/key").unwrap();
    tx.catalog_scan(&a, Included(b"a/"), Excluded(b"a0"), false, 8)
        .unwrap();
    put(&db, 1, b"b/key", Some(b"foreign"), 20);
    assert_eq!(tx.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert_eq!(
        tx.stage_catalog_writer(&b, 1).unwrap(),
        Admission::SnapshotChanged
    );
    tx.cancel_catalog_writer(&a, 1).unwrap();
    tx.cancel_catalog_writer(&a, 1).unwrap();
    assert!(!a.is_writable() && !a.is_writer_pending());
    assert!(tx.stage_catalog_writer(&a, 1).is_err());
    assert!(tx.confirm_catalog_writer(&a, 1).is_err());
    put(&db, 1, b"a/key", Some(b"new"), 30);
    let fresh = bind(&mut tx, &db, 1, b"a/");
    tx.stage_catalog_writer(&fresh, 2).unwrap();
    tx.confirm_catalog_writer(&fresh, 2).unwrap();
    tx.catalog_put(&fresh, b"a/key", b"private").unwrap();
    assert_eq!(
        tx.catalog_get(&a, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    assert_eq!(tx.catalog_get(&b, b"b/key").unwrap().value, None);
    assert_eq!(commit(&db, tx, 40).len(), 1);
}

#[test]
fn canceled_scan_adds_no_physical_scanner_lock_or_global_predicate() {
    let (_dir, db) = fixture();
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_scan(&a, Included(b"a/"), Excluded(b"a0"), false, 8)
        .unwrap();
    tx.stage_catalog_writer(&a, 1).unwrap();
    tx.cancel_catalog_writer(&a, 1).unwrap();
    std::thread::scope(|scope| {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
        let db_ref = &db;
        let other = scope.spawn(move || {
            let mut worker = db_ref.attach_worker().unwrap();
            let mut writer = worker.begin().unwrap();
            writer.put(1, b"unrelated", b"pending").unwrap();
            let _prepared = writer.prepare(request(100)).unwrap();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
        });
        ready_rx.recv().unwrap();
        // A global scanner reservation would conflict with this held writer.
        let mut prepared = tx.prepare(request(20)).unwrap();
        assert!(prepared.is_read_only());
        prepared.certify().unwrap();
        prepared.complete_read_only().unwrap();
        done_tx.send(()).unwrap();
        other.join().unwrap();
    });
}

#[test]
fn stale_attempt_cancellation_cannot_release_a_new_or_confirmed_writer() {
    let (_dir, db) = fixture();
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    let other = bind(&mut tx, &db, 1, b"a/");
    tx.stage_catalog_writer(&a, 1).unwrap();
    assert_eq!(
        tx.stage_catalog_writer(&other, 1).unwrap(),
        Admission::WriterBusy
    );
    tx.cancel_catalog_writer(&a, 1).unwrap();
    tx.stage_catalog_writer(&a, 2).unwrap();
    assert!(tx.cancel_catalog_writer(&a, 1).is_err());
    assert!(tx.confirm_catalog_writer(&a, 1).is_err());
    assert_eq!(tx.adopt_catalog_writer(&other).unwrap(), WriterBusy);
    tx.confirm_catalog_writer(&a, 2).unwrap();
    tx.catalog_put(&a, b"a/key", b"kept").unwrap();
    assert!(tx.cancel_catalog_writer(&a, 2).is_err());
    assert!(tx.confirm_catalog_writer(&other, 1).is_err());
    assert_eq!(commit(&db, tx, 10)[0].value, Some(b"kept".to_vec()));
}

#[test]
fn confirming_after_publication_keeps_original_occ_dependencies() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_get(&a, b"a/key").unwrap();
    tx.stage_catalog_writer(&a, 1).unwrap();
    put(&db, 1, b"a/key", Some(b"new"), 20);
    // No recoverable refusal after confirmations have started. OCC still
    // rejects the changed base at the original transaction's prepare.
    tx.confirm_catalog_writer(&a, 1).unwrap();
    tx.catalog_put(&a, b"a/own", b"private").unwrap();
    refuses_commit(tx);
}

#[test]
fn cancellation_preserves_other_alias_writes_and_legacy_read_conflicts() {
    let (_dir, db) = fixture();
    let mut w = db.attach_worker().unwrap();
    let mut tx = w.begin().unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    let b = bind(&mut tx, &db, 1, b"b/");
    tx.adopt_catalog_writer(&b).unwrap();
    tx.catalog_put(&b, b"b/own", b"kept").unwrap();
    tx.stage_catalog_writer(&a, 1).unwrap();
    tx.cancel_catalog_writer(&a, 1).unwrap();
    assert_eq!(commit(&db, tx, 10)[0].value, Some(b"kept".to_vec()));
    let mut tx = w.begin().unwrap();
    tx.get(1, b"a/legacy").unwrap();
    let a = bind(&mut tx, &db, 1, b"a/");
    tx.stage_catalog_writer(&a, 1).unwrap();
    tx.cancel_catalog_writer(&a, 1).unwrap();
    put(&db, 1, b"a/legacy", Some(b"foreign"), 20);
    refuses_commit(tx);
}

#[test]
fn stale_alias_refusal_preserves_a_later_alias_and_its_sealed_redo() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"20"), 20);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let old = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(
        tx.catalog_get(&old, b"a/key").unwrap().value,
        Some(b"20".to_vec())
    );
    put(&db, 1, b"a/key", Some(b"30"), 30);
    let fresh = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&old).unwrap(), SnapshotChanged);
    assert!(!old.is_writable());
    assert_eq!(tx.adopt_catalog_writer(&fresh).unwrap(), Admitted);
    tx.catalog_put(&fresh, b"a/key", b"31").unwrap();
    assert_eq!(
        tx.catalog_get(&old, b"a/key").unwrap().value,
        Some(b"20".to_vec())
    );
    assert_eq!(
        tx.catalog_get(&fresh, b"a/key").unwrap().value,
        Some(b"31".to_vec())
    );
    let rows = commit(&db, tx, 31);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].table,
            rows[0].key.as_slice(),
            rows[0].value.as_deref()
        ),
        (1, b"a/key".as_slice(), Some(b"31".as_slice()))
    );
    assert_eq!(
        db.capture_read_view()
            .unwrap()
            .get(1, b"a/key")
            .unwrap()
            .value,
        Some(b"31".to_vec())
    );
}

#[test]
fn unrelated_publication_does_not_stale_a_scanned_alias_writer() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(
        tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 4)
            .unwrap()
            .len(),
        1
    );
    put(&db, 1, b"b/key", Some(b"other"), 20);
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    tx.catalog_put(&alias, b"a/key", b"new").unwrap();
    assert_eq!(commit(&db, tx, 30).len(), 1);
}

#[test]
fn disjoint_alias_scans_share_one_physical_lock_plan() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    for (table, prefix, end) in [
        (1, b"a/".as_slice(), b"a0".as_slice()),
        (1, b"b/", b"b0"),
        (2, b"a/", b"a0"),
    ] {
        let alias = bind(&mut tx, &db, table, prefix);
        assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
        tx.catalog_put(&alias, prefix, b"new").unwrap();
        assert_eq!(
            tx.catalog_scan(&alias, Included(prefix), Excluded(end), false, 4)
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(commit(&db, tx, 30).len(), 3);
}

#[test]
fn overlapping_aliases_cannot_both_write_and_keep_private_overlays() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/one", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let writer = bind(&mut tx, &db, 1, b"a/");
    let reader = bind(&mut tx, &db, 1, b"a/");
    let wider = bind(&mut tx, &db, 1, b"");
    let narrower = bind(&mut tx, &db, 1, b"a/one");
    assert_eq!(tx.adopt_catalog_writer(&writer).unwrap(), Admitted);
    tx.catalog_put(&writer, b"a/one", b"private").unwrap();
    for other in [&reader, &wider, &narrower] {
        assert_eq!(tx.adopt_catalog_writer(other).unwrap(), WriterBusy);
        assert!(!other.is_writable());
        assert_eq!(
            tx.catalog_get(other, b"a/one").unwrap().value,
            Some(b"old".to_vec())
        );
    }
    assert!(matches!(
        tx.catalog_put(&reader, b"a/two", b"refused"),
        Err(Error::InvalidState(_))
    ));
    assert_eq!(commit(&db, tx, 30).len(), 1);
}

#[test]
fn disjoint_point_writers_retain_native_occ_concurrency() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut first = worker.begin().unwrap();
    let alias = bind(&mut first, &db, 1, b"a/");
    assert_eq!(first.adopt_catalog_writer(&alias).unwrap(), Admitted);
    first.catalog_put(&alias, b"a/one", b"first").unwrap();
    on_worker(&db, |worker| {
        let mut second = worker.begin().unwrap();
        let alias = bind(&mut second, &db, 1, b"a/");
        assert_eq!(second.adopt_catalog_writer(&alias).unwrap(), Admitted);
        second.catalog_put(&alias, b"a/two", b"second").unwrap();
        commit(&db, second, 20);
    });
    commit(&db, first, 30);
    let view = db.capture_read_view().unwrap();
    assert_eq!(
        view.get(1, b"a/one").unwrap().value,
        Some(b"first".to_vec())
    );
    assert_eq!(
        view.get(1, b"a/two").unwrap().value,
        Some(b"second".to_vec())
    );
}

#[test]
fn alias_read_and_absence_dependencies_survive_writer_adoption() {
    for present in [false, true] {
        let (_dir, db) = fixture();
        if present {
            put(&db, 1, b"a/read", Some(b"old"), 10);
        }
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        let alias = bind(&mut tx, &db, 1, b"a/");
        assert_eq!(
            tx.catalog_get(&alias, b"a/read").unwrap().value.is_some(),
            present
        );
        assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
        tx.catalog_put(&alias, b"a/write", b"private").unwrap();
        put(&db, 1, b"a/read", Some(b"changed"), 20);
        refuses_commit(tx);
        assert_eq!(
            db.capture_read_view()
                .unwrap()
                .get(1, b"a/write")
                .unwrap()
                .value,
            None
        );
    }
}

#[test]
fn alias_scan_rejects_phantoms_after_adoption() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 1)
        .unwrap();
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    tx.catalog_put(&alias, b"a/own", b"private").unwrap();
    put(&db, 1, b"a/phantom", Some(b"new"), 20);
    refuses_commit(tx);
}

#[test]
fn pending_native_writer_refuses_adoption_without_poisoning_other_aliases() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    let other = bind(&mut tx, &db, 1, b"b/");
    std::thread::scope(|scope| {
        let (ready, wait) = std::sync::mpsc::sync_channel(0);
        let (finish, resume) = std::sync::mpsc::sync_channel(0);
        let db = &db;
        let thread = scope.spawn(move || {
            let mut worker = db.attach_worker().unwrap();
            let mut tx = worker.begin().unwrap();
            tx.put(1, b"a/foreign", b"foreign").unwrap();
            let mut prepared = tx.prepare(request(20)).unwrap();
            prepared.certify().unwrap();
            ready.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(30)).unwrap();
            prepared.reject().unwrap();
        });
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), WriterBusy);
        assert!(!alias.is_writable());
        assert_eq!(tx.adopt_catalog_writer(&other).unwrap(), Admitted);
        tx.catalog_put(&other, b"b/key", b"new").unwrap();
        commit(db, tx, 30);
        finish.send(()).unwrap();
        thread.join().unwrap();
    });
}

#[test]
fn alias_scanner_cannot_certify_while_a_foreign_writer_is_prepared() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 1)
        .unwrap();
    tx.catalog_put(&alias, b"a/own", b"private").unwrap();
    // Keep the affine transaction on its lane while a foreign worker owns
    // the physical row and shared writer reservation.
    std::thread::scope(|scope| {
        let (ready, wait) = std::sync::mpsc::sync_channel(0);
        let (finish, resume) = std::sync::mpsc::sync_channel(0);
        let db = &db;
        let thread = scope.spawn(move || {
            let mut worker = db.attach_worker().unwrap();
            let mut foreign = worker.begin().unwrap();
            foreign.put(1, b"a/foreign", b"new").unwrap();
            let mut prepared = foreign.prepare(request(21)).unwrap();
            prepared.certify().unwrap();
            ready.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(30)).unwrap();
            prepared.reject().unwrap();
        });
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        refuses_commit(tx);
        finish.send(()).unwrap();
        thread.join().unwrap();
    });
}

#[test]
fn snapshot_reader_cannot_adopt_or_mutate_a_catalog_writer() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"original"), 10);
    let mut worker = db.attach_worker().unwrap();
    for operation in 0..4 {
        let mut reader = worker.begin_snapshot_read().unwrap();
        let alias = bind(&mut reader, &db, 1, b"a/");
        let result = match operation {
            0 => reader.adopt_catalog_writer(&alias).map(|_| ()),
            1 => reader.stage_catalog_writer(&alias, 1).map(|_| ()),
            2 => reader.catalog_put(&alias, b"a/key", b"unexpected"),
            _ => reader.catalog_delete(&alias, b"a/key"),
        };
        assert!(matches!(result, Err(Error::InvalidState(_))));
        assert!(!alias.is_writable() && !alias.is_writer_pending());
        assert!(matches!(
            reader.prepare(request(20)),
            Err(Error::InvalidState(_))
        ));
    }
    let mut check = worker.begin().unwrap();
    assert_eq!(check.get(1, b"a/key").unwrap(), Some(b"original".to_vec()));
    check.rollback();
}

#[test]
fn snapshot_reader_switches_streams_without_rebinding_catalog_views() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"stream"), 10);
    let (retained, _, _) = db.capture_read_snapshot(1, b"a/key").unwrap();
    put(&db, 1, b"a/key", Some(b"alias"), 20);
    let view = db.capture_catalog_read_view(1, b"a/").unwrap();
    put(&db, 1, b"a/key", Some(b"begin"), 30);
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin_snapshot_read().unwrap();
    let alias = reader.bind_catalog_view(view).unwrap();
    let begin = reader.capture_read_snapshot().unwrap();
    reader.replace_read_snapshot(Some(retained)).unwrap();
    put(&db, 1, b"a/key", Some(b"later"), 40);
    assert_eq!(reader.get(1, b"a/key").unwrap(), Some(b"begin".to_vec()));
    assert_eq!(
        reader.get_read_only(1, b"a/key").unwrap(),
        Some(b"stream".to_vec())
    );
    assert_eq!(
        reader.catalog_get(&alias, b"a/key").unwrap().value,
        Some(b"alias".to_vec())
    );
    reader.replace_read_snapshot(Some(begin)).unwrap();
    assert_eq!(
        reader.get_read_only(1, b"a/key").unwrap(),
        Some(b"begin".to_vec())
    );
    let rows = reader
        .catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 8)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, Some(b"alias".to_vec()));
    let mut prepared = reader.prepare(request(50)).unwrap();
    prepared.certify().unwrap();
    prepared.complete_read_only().unwrap();
}

#[test]
fn snapshot_reader_rejects_newer_catalog_and_stream_at_same_log_position() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"begin"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut reader = worker.begin_snapshot_read().unwrap();
    let alias = bind(&mut reader, &db, 1, b"a/");
    // The distributed publication has no log prefix. Its newer generation
    // must not leak through either API while this alias is retained.
    put(&db, 1, b"a/key", Some(b"future"), 20);
    let future_view = db.capture_catalog_read_view(1, b"a/").unwrap();
    let (future, position, _) = db.capture_read_snapshot(1, b"a/key").unwrap();
    assert_eq!(reader.position(), position);
    assert!(matches!(
        reader.bind_catalog_view(future_view),
        Err(Error::Conflict)
    ));
    assert_eq!(
        reader.catalog_get(&alias, b"a/key").unwrap().value,
        Some(b"begin".to_vec())
    );
    assert!(matches!(
        reader.replace_read_snapshot(Some(future)),
        Err(Error::InvalidState(_))
    ));
    assert!(reader.prepare(request(30)).is_err());
}

#[test]
fn read_only_aliases_complete_against_their_original_snapshots() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_get(&alias, b"a/key").unwrap();
    tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 1)
        .unwrap();
    put(&db, 1, b"a/key", Some(b"new"), 20);
    assert_eq!(
        tx.catalog_get(&alias, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    let mut prepared = tx.prepare(request(30)).unwrap();
    assert!(prepared.is_read_only());
    prepared.certify().unwrap();
    prepared.complete_read_only().unwrap();
}

#[test]
fn alias_scan_merges_only_its_own_intents_and_rollback_discards_them() {
    let (_dir, db) = fixture();
    for key in [b"a/1", b"a/3", b"a/5"] {
        put(&db, 1, key, Some(key), 10);
    }
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let writer = bind(&mut tx, &db, 1, b"a/");
    let reader = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&writer).unwrap(), Admitted);
    tx.catalog_delete(&writer, b"a/1").unwrap();
    tx.catalog_put(&writer, b"a/2", b"two").unwrap();
    tx.catalog_put(&writer, b"a/3", b"three").unwrap();
    tx.catalog_put(&writer, b"a/6", b"six").unwrap();
    for (reverse, expected) in [(false, vec![b"a/2", b"a/3"]), (true, vec![b"a/6", b"a/5"])] {
        let rows = tx
            .catalog_scan(&writer, Included(b"a/"), Excluded(b"a0"), reverse, 2)
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.key.as_slice())
                .collect::<Vec<_>>(),
            expected
        );
    }
    let rows = tx
        .catalog_scan(&reader, Excluded(b"a/1"), Included(b"a/5"), false, 4)
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.value.as_deref().unwrap())
            .collect::<Vec<_>>(),
        vec![b"a/3", b"a/5"]
    );
    tx.rollback();
    let view = db.capture_read_view().unwrap();
    assert_eq!(view.get(1, b"a/1").unwrap().value, Some(b"a/1".to_vec()));
    assert_eq!(view.get(1, b"a/2").unwrap().value, None);
    assert_eq!(view.get(1, b"a/3").unwrap().value, Some(b"a/3".to_vec()));
}

#[test]
fn legacy_observations_remain_required_when_catalogs_are_added() {
    for scan in [false, true] {
        let (_dir, db) = fixture();
        put(&db, 1, b"b/key", Some(b"old"), 10);
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        let alias = bind(&mut tx, &db, 1, b"a/");
        assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
        tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 1)
            .unwrap();
        if scan {
            tx.scan(1, b"b/", Some(b"b0"), 1).unwrap();
        } else {
            tx.get(1, b"b/key").unwrap();
        }
        tx.catalog_put(&alias, b"a/own", b"private").unwrap();
        put(&db, 1, b"b/key", Some(b"changed"), 20);
        refuses_commit(tx);
    }
}

#[test]
fn legacy_writes_and_alias_writes_refuse_overlap_before_effects() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    tx.put(1, b"a/legacy", b"legacy").unwrap();
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), WriterBusy);
    assert!(!alias.is_writable());
    assert_eq!(commit(&db, tx, 10).len(), 1);
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    assert!(matches!(
        tx.put(1, b"a/legacy", b"refused"),
        Err(Error::InvalidState(_))
    ));
    tx.catalog_put(&alias, b"a/new", b"alias").unwrap();
    assert_eq!(commit(&db, tx, 20).len(), 1);
}

#[test]
fn range_dependency_includes_original_tombstones_and_omitted_rows() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/1", Some(b"first"), 10);
    put(&db, 1, b"a/2", Some(b"last"), 40);
    put(&db, 1, b"a/3", None, 50);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    let rows = tx
        .catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 1)
        .unwrap();
    assert_eq!(rows[0].commit_time, time(10));
    put(&db, 1, b"a/3", None, 60);
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/"), Excluded(b"a0"))
            .unwrap(),
        time(50).timestamp()
    );
    assert_eq!(
        tx.catalog_range_dependency(&alias, Included(b"a/2"), Excluded(b"a/2"))
            .unwrap(),
        MakoTimestamp::ZERO
    );
    tx.rollback();
}

#[test]
fn binding_clones_shares_capacity_and_foreign_handles_are_rejected() {
    let (_dir, db) = fixture();
    let (_other_dir, other) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let view = db.capture_catalog_read_view(1, b"a/").unwrap();
    let alias = tx.bind_catalog_view(view.clone()).unwrap();
    for _ in 0..256 {
        let copy = tx.bind_catalog_view(view.clone()).unwrap();
        assert_eq!(tx.adopt_catalog_writer(&copy).unwrap(), Admitted);
    }
    assert!(alias.is_writable());
    assert!(matches!(
        tx.bind_catalog_view(other.capture_catalog_read_view(1, b"a/").unwrap()),
        Err(Error::InvalidState(_))
    ));
    tx.rollback();
    let mut later = worker.begin().unwrap();
    let own = bind(&mut later, &db, 1, b"b/");
    assert!(matches!(
        later.catalog_get(&alias, b"a/key"),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        later.adopt_catalog_writer(&alias),
        Err(Error::InvalidState(_))
    ));
    assert_eq!(later.adopt_catalog_writer(&own).unwrap(), Admitted);
    later.catalog_put(&own, b"b/key", b"own").unwrap();
    commit(&db, later, 10);
}

#[test]
fn aliases_enforce_binary_bounds_and_capacity_before_writing() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a\xff", Some(b"edge"), 10);
    put(&db, 2, b"\xff", Some(b"high"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a\xff");
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    assert!(matches!(
        tx.catalog_put(&alias, b"b", b"outside"),
        Err(Error::InvalidState(_))
    ));
    assert!(matches!(
        tx.catalog_get(&alias, b"b"),
        Err(Error::InvalidState(_))
    ));
    for limit in [0, 1] {
        assert!(matches!(
            tx.catalog_scan(&alias, Unbounded, Excluded(b"b"), false, limit),
            Err(Error::InvalidState(_))
        ));
        assert!(matches!(
            tx.catalog_scan(&alias, Included(b"a\xff"), Included(b"b"), false, limit),
            Err(Error::InvalidState(_))
        ));
    }
    assert!(matches!(
        tx.catalog_scan(&alias, Included(b"a\xff"), Excluded(b"b"), false, 4097),
        Err(Error::TooLarge)
    ));
    let mut max = b"a\xff".to_vec();
    max.resize(sto_rocksdb::MAX_KEY_BYTES, b'z');
    tx.catalog_put(&alias, &max, b"maximum").unwrap();
    let mut sentinel = max.clone();
    sentinel.push(0);
    assert!(matches!(
        tx.catalog_put(&alias, &sentinel, b"too long"),
        Err(Error::TooLarge)
    ));
    let rows = tx
        .catalog_scan(&alias, Included(&max), Excluded(&sentinel), true, 1)
        .unwrap();
    assert_eq!(rows[0].value, Some(b"maximum".to_vec()));
    let high = bind(&mut tx, &db, 2, b"\xff");
    assert_eq!(
        tx.catalog_scan(&high, Included(b"\xff"), Unbounded, false, 1)
            .unwrap()[0]
            .value,
        Some(b"high".to_vec())
    );
    commit(&db, tx, 20);
}

#[test]
fn abandoned_submitted_alias_intents_fence_retained_views() {
    let (_dir, db) = fixture();
    let view = db.capture_catalog_read_view(1, b"a/").unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = tx.bind_catalog_view(view.clone()).unwrap();
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    tx.catalog_put(&alias, b"a/key", b"unknown").unwrap();
    let mut prepared = tx.prepare(request(10)).unwrap();
    prepared.certify().unwrap();
    prepared.mark_submitted().unwrap();
    prepared.mark_unknown().unwrap();
    drop(prepared);
    assert!(matches!(view.get(b"a/key"), Err(Error::Fenced)));
    assert!(matches!(worker.begin(), Err(Error::Fenced)));
}

#[test]
fn scanned_old_alias_stays_read_only_when_a_fresh_alias_commits() {
    let (_dir, db) = fixture();
    put(&db, 1, b"a/key", Some(b"old"), 10);
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let old = bind(&mut tx, &db, 1, b"a/");
    tx.catalog_scan(&old, Included(b"a/"), Excluded(b"a0"), false, 4)
        .unwrap();
    put(&db, 1, b"a/key", Some(b"new"), 20);
    assert_eq!(tx.adopt_catalog_writer(&old).unwrap(), SnapshotChanged);
    let fresh = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&fresh).unwrap(), Admitted);
    tx.catalog_put(&fresh, b"a/key", b"private").unwrap();
    assert_eq!(
        tx.catalog_scan(&old, Included(b"a/"), Excluded(b"a0"), true, 4)
            .unwrap()[0]
            .value,
        Some(b"old".to_vec())
    );
    commit(&db, tx, 30);
}

#[test]
fn alias_point_intents_use_the_canonical_native_row_lock() {
    let (_dir, db) = fixture();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
    tx.catalog_put(&alias, b"a/key", b"private").unwrap();
    let mut prepared = tx.prepare(request(10)).unwrap();
    prepared.certify().unwrap();
    on_worker(&db, |worker| {
        let mut contender = worker.begin().unwrap();
        contender.put(1, b"a/key", b"foreign").unwrap();
        refuses_commit(contender);
    });
    install(&db, &mut prepared, 10);
    assert_eq!(
        db.capture_read_view()
            .unwrap()
            .get(1, b"a/key")
            .unwrap()
            .value,
        Some(b"private".to_vec())
    );
}

#[test]
fn catalog_aliases_reject_storage_replacement_and_reopen_committed_rows() {
    let (dir, db) = fixture();
    {
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        let alias = bind(&mut tx, &db, 1, b"a/");
        assert_eq!(tx.adopt_catalog_writer(&alias).unwrap(), Admitted);
        tx.catalog_put(&alias, b"a/key", b"committed").unwrap();
        commit(&db, tx, 10);
    }
    drop(db);
    let db = Database::open_distributed(dir.path().join("db"), 7, true).unwrap();
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert_eq!(
        tx.catalog_get(&alias, b"a/key").unwrap().value,
        Some(b"committed".to_vec())
    );
    let (_donor_dir, donor) = fixture();
    let position = sto_rocksdb::Position { index: 1, term: 1 };
    donor
        .apply_distributed(
            Some(&sto_rocksdb::distributed::Prefix {
                position,
                fingerprint: [1; 32],
            }),
            &[Row {
                table: 1,
                key: b"a/key".to_vec(),
                value: Some(b"replacement".to_vec()),
                commit_time: time(20),
            }],
            &vec![],
        )
        .unwrap();
    let checkpoint = dir.path().join("checkpoint");
    donor.create_checkpoint(&checkpoint, position).unwrap();
    db.publish_checkpoint(&checkpoint, position).unwrap();
    assert!(matches!(
        tx.catalog_get(&alias, b"a/key"),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        tx.adopt_catalog_writer(&alias),
        Err(Error::Conflict)
    ));
    refuses_commit(tx);
    let mut fresh = worker.begin().unwrap();
    let alias = bind(&mut fresh, &db, 1, b"a/");
    assert_eq!(
        fresh.catalog_get(&alias, b"a/key").unwrap().value,
        Some(b"replacement".to_vec())
    );
    fresh.rollback();
}

#[test]
fn alias_scan_byte_budget_covers_both_native_rows_and_private_intents() {
    let (_dir, db) = fixture();
    let value = vec![b'x'; sto_core::limits::MAX_VALUE];
    for key in [b"a/1", b"a/2", b"a/3", b"a/4", b"a/5"] {
        put(&db, 1, key, Some(&value), 10);
    }
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    let alias = bind(&mut tx, &db, 1, b"a/");
    assert!(matches!(
        tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), false, 5),
        Err(Error::TooLarge)
    ));
    assert_eq!(
        tx.catalog_scan(&alias, Included(b"a/"), Excluded(b"a0"), true, 1)
            .unwrap()
            .len(),
        1
    );
    let private = bind(&mut tx, &db, 1, b"b/");
    assert_eq!(tx.adopt_catalog_writer(&private).unwrap(), Admitted);
    for key in [b"b/1", b"b/2", b"b/3", b"b/4", b"b/5"] {
        tx.catalog_put(&private, key, &value).unwrap();
    }
    assert!(matches!(
        tx.catalog_scan(&private, Included(b"b/"), Excluded(b"b0"), true, 5),
        Err(Error::TooLarge)
    ));
    assert_eq!(
        tx.catalog_scan(&private, Included(b"b/"), Excluded(b"b0"), false, 1)
            .unwrap()
            .len(),
        1
    );
    tx.rollback();
}
