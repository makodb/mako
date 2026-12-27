#![cfg(mtree_native_integration)]
use std::ops::Bound::*;
use sto_core::clock::{
    distributed::{CommitTime, DistributedTerm},
    MakoTimestamp,
};
use sto_masstree_api::native::CatalogWriterAdmission as Admission;
use sto_masstree_api::native::*;

fn time(n: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 48) + n, 123, 1).unwrap(),
        DistributedTerm::new(1).unwrap(),
    )
}
fn setup() -> (Database, Worker, Table) {
    let db = Database::new(DatabaseConfig::default()).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(TableConfig::default()).unwrap();
    (db, worker, table)
}
fn bind(db: &Database, table: &Table, p: &mut Participant<'_>, prefix: &[u8]) -> CatalogAlias {
    p.bind_catalog_view(db.capture_catalog_read_view(table, prefix).unwrap())
        .unwrap()
}
fn finish(mut p: Participant<'_>) -> Vec<PreparedRow> {
    p.lock().unwrap();
    p.validate().unwrap();
    let stamp = p.timestamp().unwrap();
    let redo = p.prepared_rows(stamp).unwrap();
    p.install(stamp).unwrap();
    assert_eq!(p.finish(false).unwrap().disposition, 2);
    redo
}
fn publish(db: &Database, table: &Table, key: &[u8], value: Option<&[u8]>, stamp: CommitTime) {
    std::thread::scope(|s| {
        s.spawn(|| {
            db.worker()
                .unwrap()
                .replay(table, key, value, stamp)
                .unwrap()
        })
        .join()
        .unwrap();
    });
}
fn scan(
    p: &mut Participant<'_>,
    alias: &CatalogAlias,
    reverse: bool,
    limit: usize,
) -> VersionedScan {
    // All fixture aliases use a/ or b/; the slash's successor bounds that scope.
    let mut end = alias.prefix().to_vec();
    *end.last_mut().unwrap() += 1;
    p.catalog_scan(
        alias,
        Included(alias.prefix()),
        Excluded(&end),
        reverse,
        limit,
    )
    .unwrap()
}

#[test]
fn stale_alias_refusal_preserves_fresh_writer_and_old_private_view() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"20"), time(20))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let old = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.catalog_get(&old, b"a/key").unwrap().value,
        Some(b"20".to_vec())
    );
    publish(&db, &table, b"a/key", Some(b"30"), time(30));
    let fresh = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.adopt_catalog_writer(&old).unwrap(),
        CatalogAdmission::SnapshotChanged
    );
    assert!(!old.is_writable());
    assert_eq!(
        p.adopt_catalog_writer(&fresh).unwrap(),
        CatalogAdmission::Admitted
    );
    p.catalog_mutate(&fresh, 7, Mutation::Put, b"a/key", b"31", false)
        .unwrap();
    assert_eq!(
        p.catalog_get(&fresh, b"a/key").unwrap(),
        VersionedValue {
            value: Some(b"31".to_vec()),
            commit_time: time(30)
        }
    );
    assert_eq!(
        p.catalog_get(&old, b"a/key").unwrap().value,
        Some(b"20".to_vec())
    );
    assert_eq!(scan(&mut p, &old, false, 8).rows[0].value, b"20");
    assert_eq!(scan(&mut p, &fresh, false, 8).rows[0].value, b"31");
    let redo = finish(p);
    assert_eq!(redo.len(), 1);
    assert_eq!(redo[0].value, Some(b"31".to_vec()));
}

#[test]
fn read_only_alias_observations_survive_later_publications() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(1))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.catalog_get(&a, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    assert_eq!(p.catalog_get(&a, b"a/missing").unwrap().value, None);
    scan(&mut p, &a, false, 8);
    publish(&db, &table, b"a/key", Some(b"new"), time(2));
    publish(&db, &table, b"a/missing", Some(b"new"), time(3));
    assert_eq!(scan(&mut p, &a, false, 8).rows.len(), 1);
    assert!(finish(p).is_empty());
}

#[test]
fn duplicate_views_share_binding_but_independent_aliases_cannot_both_write() {
    let (db, mut worker, table) = setup();
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = p.bind_catalog_view(view.clone()).unwrap();
    let clone = p.bind_catalog_view(view).unwrap();
    let other = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    assert!(clone.is_writable());
    assert_eq!(
        p.adopt_catalog_writer(&other).unwrap(),
        CatalogAdmission::WriterBusy
    );
    p.catalog_mutate(&clone, 1, Mutation::Put, b"a/new", b"private", false)
        .unwrap();
    assert_eq!(p.catalog_get(&other, b"a/new").unwrap().value, None);
    assert!(scan(&mut p, &other, false, 8).rows.is_empty());
    assert_eq!(scan(&mut p, &a, false, 8).rows[0].value, b"private");
    assert_eq!(finish(p).len(), 1);
}

#[test]
fn scoped_scans_ignore_other_catalog_commits_and_keep_own_locks() {
    let (db, mut worker, table) = setup();
    let second = worker.create_table(TableConfig::default()).unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let c = bind(&db, &second, &mut p, b"a/");
    scan(&mut p, &a, false, 8);
    publish(&db, &table, b"b/foreign", Some(b"foreign"), time(1));
    for alias in [&a, &c] {
        assert_eq!(
            p.adopt_catalog_writer(alias).unwrap(),
            CatalogAdmission::Admitted
        );
        scan(&mut p, alias, false, 8);
    }
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/x", b"first", true)
        .unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/x", b"final", true)
        .unwrap();
    p.catalog_mutate(&c, 2, Mutation::Put, b"a/x", b"second", true)
        .unwrap();
    assert_eq!(scan(&mut p, &a, false, 8).rows[0].value, b"final");
    let redo = finish(p);
    assert_eq!(redo.len(), 2);
    assert_eq!(
        redo.iter()
            .filter(|r| r.value.as_deref() == Some(b"final".as_slice()))
            .count(),
        1
    );
    assert_eq!(
        redo.iter()
            .filter(|r| r.value.as_deref() == Some(b"second".as_slice()))
            .count(),
        1
    );
}

#[test]
fn disjoint_scopes_can_both_write_and_read_their_private_values() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &table, &mut p, b"b/");
    for (alias, key) in [(&a, b"a/new"), (&b, b"b/new")] {
        scan(&mut p, alias, false, 8);
        assert_eq!(
            p.adopt_catalog_writer(alias).unwrap(),
            CatalogAdmission::Admitted
        );
        p.catalog_mutate(alias, 1, Mutation::Put, key, key, true)
            .unwrap();
        assert_eq!(scan(&mut p, alias, false, 8).rows[0].key, key);
    }
    assert_eq!(finish(p).len(), 2);
}

#[test]
fn writer_scan_rejects_phantom_after_adoption() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    scan(&mut p, &a, false, 8);
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"own", false)
        .unwrap();
    publish(&db, &table, b"a/phantom", Some(b"other"), time(1));
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert_eq!(view.get(b"a/own").unwrap().value, None);
    assert_eq!(
        view.get(b"a/phantom").unwrap().value,
        Some(b"other".to_vec())
    );
}

#[test]
fn original_point_dependency_survives_adoption_and_unrelated_private_write() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/read", Some(b"old"), time(1))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.catalog_get(&a, b"a/read").unwrap();
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    publish(&db, &table, b"a/read", Some(b"new"), time(2));
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"private", false)
        .unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}

#[test]
fn original_absence_detects_insert_delete_aba_after_adoption() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(p.catalog_get(&a, b"a/absent").unwrap().value, None);
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    publish(&db, &table, b"a/absent", Some(b"transient"), time(1));
    publish(&db, &table, b"a/absent", None, time(2));
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"private", false)
        .unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}

#[test]
fn disjoint_point_writers_share_catalog_without_global_conflict() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/one", b"one", false)
        .unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut w = db.worker().unwrap();
            let mut q = w.begin_participant(1).unwrap();
            let b = bind(&db, &table, &mut q, b"a/");
            assert_eq!(
                q.adopt_catalog_writer(&b).unwrap(),
                CatalogAdmission::Admitted
            );
            q.catalog_mutate(&b, 1, Mutation::Put, b"a/two", b"two", false)
                .unwrap();
            finish(q);
        })
        .join()
        .unwrap()
    });
    finish(p);
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert_eq!(
        view.scan(Included(b"a/"), Excluded(b"a0"), false, 8)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn scans_overlay_native_intents_in_both_directions_and_retain_dependency_time() {
    let (db, mut worker, table) = setup();
    for (key, value, stamp) in [
        (b"a/a", Some(b"old".as_slice()), 10),
        (b"a/c", Some(b"gone".as_slice()), 20),
        (b"a/z", None, 90),
    ] {
        worker.replay(&table, key, value, time(stamp)).unwrap();
    }
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::Admitted
    );
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/a", b"updated", false)
        .unwrap();
    p.catalog_mutate(&a, 1, Mutation::Insert, b"a/b", b"inserted", false)
        .unwrap();
    p.catalog_mutate(&a, 1, Mutation::Remove, b"a/c", b"", false)
        .unwrap();
    for reverse in [false, true] {
        let page = scan(&mut p, &a, reverse, 1);
        assert_eq!(page.read_dependency, time(90).timestamp());
        assert_eq!(page.rows.len(), 1);
        assert_eq!(
            page.rows[0].value,
            if reverse {
                b"inserted".as_slice()
            } else {
                b"updated".as_slice()
            }
        );
        let full = scan(&mut p, &a, reverse, 8);
        assert_eq!(full.rows.len(), 2);
        let updated = full.rows.iter().find(|r| r.key == b"a/a").unwrap();
        assert_eq!(updated.commit_time, time(10));
    }
    let redo = finish(p);
    assert_eq!(redo.len(), 3);
    assert!(redo.iter().any(|r| r.key == b"a/c" && r.value.is_none()));
}

#[test]
fn ordinary_write_overlap_refusals_preserve_alias_and_legacy_intents() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &table, &mut p, b"b/");
    p.mutate(&table, 1, Mutation::Put, b"a/legacy", b"legacy", false)
        .unwrap();
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::WriterBusy
    );
    assert_eq!(
        p.adopt_catalog_writer(&b).unwrap(),
        CatalogAdmission::Admitted
    );
    for mutation in [Mutation::Put, Mutation::Insert, Mutation::Remove] {
        assert_eq!(
            p.mutate(&table, 1, mutation, b"b/overlap", b"bad", false)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidUse
        );
    }
    p.catalog_mutate(&b, 1, Mutation::Put, b"b/own", b"own", false)
        .unwrap();
    let redo = finish(p);
    assert_eq!(redo.len(), 2);
    assert!(redo.iter().all(|r| r.key != b"b/overlap"));
}

#[test]
fn alias_handles_survive_retain_but_not_a_new_participant() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.adopt_catalog_writer(&a).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"first", true)
        .unwrap();
    p.retain();
    let mut p = worker.resume_participant().unwrap();
    assert!(a.is_writable());
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"last", true)
        .unwrap();
    assert_eq!(finish(p)[0].value, Some(b"last".to_vec()));
    let mut p = worker.begin_participant(1).unwrap();
    let b = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.catalog_get(&a, b"a/row").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        p.catalog_get(&b, b"a/row").unwrap().value,
        Some(b"last".to_vec())
    );
    finish(p);
}

#[test]
fn invalid_scopes_and_read_only_mutations_leave_participant_usable() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.catalog_get(&a, b"b/no").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        p.catalog_scan(&a, Unbounded, Unbounded, false, 1)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        p.catalog_scan(&a, Included(b"a/"), Excluded(b"a0"), false, 4097)
            .unwrap_err()
            .kind,
        ErrorKind::Capacity
    );
    assert_eq!(
        p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"bad", false)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    p.adopt_catalog_writer(&a).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"good", false)
        .unwrap();
    assert_eq!(finish(p)[0].value, Some(b"good".to_vec()));
}

#[test]
fn rollback_releases_native_writes_and_catalog_bindings() {
    let (db, mut worker, table) = setup();
    for _ in 0..140 {
        let mut p = worker.begin_participant(1).unwrap();
        let a = bind(&db, &table, &mut p, b"a/");
        scan(&mut p, &a, false, 8);
        p.adopt_catalog_writer(&a).unwrap();
        p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"private", true)
            .unwrap();
        p.finish(false).unwrap();
    }
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    assert!(view.catalog_facts().unwrap().is_current());
    assert_eq!(view.get(b"a/row").unwrap().value, None);
}

#[test]
fn fencing_invalidates_alias_reads_and_writer_admission() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.catalog_get(&a, b"a/missing").unwrap();
    db.fence();
    assert_eq!(
        p.catalog_get(&a, b"a/missing").unwrap_err().kind,
        ErrorKind::Fatal
    );
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap_err().kind,
        ErrorKind::Fatal
    );
    p.finish(false).unwrap();
}

#[test]
fn foreign_prepared_writer_refuses_adoption_without_poisoning_other_catalog() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &table, &mut p, b"b/");
    std::thread::scope(|s| {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
        let (db, table) = (&db, &table);
        let other = s.spawn(move || {
            let mut w = db.worker().unwrap();
            let mut q = w.begin_participant(1).unwrap();
            q.mutate(table, 1, Mutation::Put, b"a/foreign", b"foreign", true)
                .unwrap();
            q.validate().unwrap();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            q.finish(false).unwrap();
        });
        ready_rx.recv().unwrap();
        assert_eq!(
            p.adopt_catalog_writer(&a).unwrap(),
            CatalogAdmission::WriterBusy
        );
        assert_eq!(
            p.adopt_catalog_writer(&b).unwrap(),
            CatalogAdmission::Admitted
        );
        scan(&mut p, &b, false, 8);
        p.catalog_mutate(&b, 1, Mutation::Put, b"b/own", b"own", true)
            .unwrap();
        finish(p);
        done_tx.send(()).unwrap();
        other.join().unwrap();
    });
}

#[test]
fn foreign_unpublished_writer_in_scan_scope_prevents_validation() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.adopt_catalog_writer(&a).unwrap();
    scan(&mut p, &a, false, 8);
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"own", true)
        .unwrap();
    std::thread::scope(|s| {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
        let (db, table) = (&db, &table);
        let other = s.spawn(move || {
            let mut w = db.worker().unwrap();
            let mut q = w.begin_participant(1).unwrap();
            q.mutate(table, 1, Mutation::Put, b"a/foreign", b"foreign", true)
                .unwrap();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            q.finish(false).unwrap();
        });
        ready_rx.recv().unwrap();
        assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
        p.finish(false).unwrap();
        done_tx.send(()).unwrap();
        other.join().unwrap();
    });
}

#[test]
fn ordinary_writer_contends_on_same_native_row_lock_as_alias() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(1))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.adopt_catalog_writer(&a).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/key", b"alias", true)
        .unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut w = db.worker().unwrap();
            let mut q = w.begin_participant(1).unwrap();
            let conflict = match q.mutate(&table, 1, Mutation::Put, b"a/key", b"ordinary", false) {
                Ok(_) => q.lock().unwrap_err(),
                Err(e) => e,
            };
            assert_eq!(conflict.kind, ErrorKind::Conflict);
            q.finish(false).unwrap();
        })
        .join()
        .unwrap()
    });
    assert_eq!(finish(p)[0].value, Some(b"alias".to_vec()));
}

#[test]
fn legacy_point_and_scan_dependencies_survive_binding_read_only_aliases() {
    let (db, mut worker, table) = setup();
    for range in [false, true] {
        let mut p = worker.begin_participant(1).unwrap();
        if range {
            p.scan(&table, Included(b"a/"), Excluded(b"a0"), false, 8)
                .unwrap();
        } else {
            p.get(&table, b"a/point").unwrap();
        }
        let a = bind(&db, &table, &mut p, b"a/");
        scan(&mut p, &a, false, 8);
        publish(
            &db,
            &table,
            if range { b"a/phantom" } else { b"a/point" },
            Some(b"new"),
            time(10),
        );
        assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
        p.finish(false).unwrap();
    }
}

#[test]
fn journal_ids_remain_bijective_and_redo_recovers_all_aliases() {
    let (db, mut worker, table) = setup();
    let second = worker.create_table(TableConfig::default()).unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &second, &mut p, b"a/");
    p.adopt_catalog_writer(&a).unwrap();
    p.adopt_catalog_writer(&b).unwrap();
    p.catalog_mutate(&a, 17, Mutation::Put, b"a/row", b"first", false)
        .unwrap();
    for id in [0, 0x8000, 18] {
        assert_eq!(
            p.catalog_mutate(&a, id, Mutation::Put, b"a/bad", b"bad", false)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidUse
        );
    }
    assert_eq!(
        p.catalog_mutate(&b, 17, Mutation::Put, b"a/row", b"bad", false)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    p.catalog_mutate(&b, 18, Mutation::Put, b"a/row", b"second", false)
        .unwrap();
    let redo = finish(p);
    assert_eq!(redo.len(), 2);
    drop(worker);
    drop(table);
    drop(second);
    drop(db);
    let (_db, mut worker, first) = setup();
    let second = worker.create_table(TableConfig::default()).unwrap();
    for row in redo {
        let table = if row.table == 17 {
            &first
        } else {
            assert_eq!(row.table, 18);
            &second
        };
        worker
            .replay(table, &row.key, row.value.as_deref(), row.commit_time)
            .unwrap();
    }
    let mut p = worker.begin_participant(1).unwrap();
    assert_eq!(
        p.get(&first, b"a/row").unwrap().value,
        Some(b"first".to_vec())
    );
    assert_eq!(
        p.get(&second, b"a/row").unwrap().value,
        Some(b"second".to_vec())
    );
    finish(p);
}

#[test]
fn abandoned_installed_alias_participant_fences_worker_and_keeps_published_rows() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.adopt_catalog_writer(&a).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/row", b"installed", false)
        .unwrap();
    p.validate().unwrap();
    let stamp = p.timestamp().unwrap();
    p.install(stamp).unwrap();
    drop(p);
    assert_eq!(
        worker.begin_participant(1).err().unwrap().kind,
        ErrorKind::UnknownOutcome
    );
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut w = db.worker().unwrap();
            let mut p = w.begin_participant(1).unwrap();
            assert_eq!(
                p.get(&table, b"a/row").unwrap().value,
                Some(b"installed".to_vec())
            );
            p.finish(false).unwrap();
        })
        .join()
        .unwrap()
    });
}

#[test]
fn aliases_share_cloned_pins_and_release_capacity_after_completion() {
    let (db, mut worker, table) = setup();
    let views: Vec<_> = (0..128)
        .map(|_| db.capture_catalog_read_view(&table, b"a/").unwrap())
        .collect();
    let mut p = worker.begin_participant(1).unwrap();
    let aliases: Vec<_> = views
        .iter()
        .map(|v| p.bind_catalog_view(v.clone()).unwrap())
        .collect();
    for view in &views {
        // At capacity a cloned view reuses its binding and its native pin.
        p.bind_catalog_view(view.clone()).unwrap();
    }
    assert_eq!(
        db.capture_catalog_read_view(&table, b"a/")
            .err()
            .unwrap()
            .kind,
        ErrorKind::Capacity
    );
    p.adopt_catalog_writer(&aliases[0]).unwrap();
    p.catalog_mutate(&aliases[0], 1, Mutation::Put, b"a/row", b"own", false)
        .unwrap();
    for alias in &aliases[1..] {
        assert_eq!(
            p.adopt_catalog_writer(alias).unwrap(),
            CatalogAdmission::WriterBusy
        );
        assert_eq!(p.catalog_get(alias, b"a/row").unwrap().value, None);
    }
    finish(p);
    drop(aliases);
    drop(views);
    assert!(db
        .capture_catalog_read_view(&table, b"a/")
        .unwrap()
        .catalog_facts()
        .unwrap()
        .is_current());
}

#[test]
fn foreign_database_views_and_large_arguments_fail_without_replacing_healthy_alias() {
    let (db, mut worker, table) = setup();
    let (foreign, view) = std::thread::spawn(|| {
        let (db, worker, table) = setup();
        let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
        drop(worker);
        (db, view)
    })
    .join()
    .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(
        p.bind_catalog_view(view).err().unwrap().kind,
        ErrorKind::InvalidUse
    );
    let mut oversized = b"a/".to_vec();
    oversized.resize(sto_core::limits::MAX_KEY + 1, 0);
    assert_eq!(
        p.catalog_get(&a, &oversized).unwrap_err().kind,
        ErrorKind::Capacity
    );
    p.adopt_catalog_writer(&a).unwrap();
    assert_eq!(
        p.catalog_mutate(
            &a,
            1,
            Mutation::Put,
            b"a/bad",
            &vec![0; sto_core::limits::MAX_VALUE + 1],
            false
        )
        .unwrap_err()
        .kind,
        ErrorKind::Capacity
    );
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"good", false)
        .unwrap();
    assert_eq!(finish(p).len(), 1);
    drop(foreign);
}

#[test]
fn first_read_after_foreign_publication_cannot_certify_old_value_as_current() {
    let (db, mut worker, table) = setup();
    for present in [false, true] {
        let table = if present {
            worker.create_table(TableConfig::default()).unwrap()
        } else {
            table.clone()
        };
        if present {
            worker
                .replay(&table, b"a/read", Some(b"old"), time(10))
                .unwrap();
        }
        let mut p = worker.begin_participant(1).unwrap();
        let a = bind(&db, &table, &mut p, b"a/");
        p.adopt_catalog_writer(&a).unwrap();
        publish(&db, &table, b"a/read", Some(b"new"), time(20));
        assert_eq!(
            p.catalog_get(&a, b"a/read").unwrap().value,
            present.then(|| b"old".to_vec())
        );
        p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"private", false)
            .unwrap();
        assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
        p.finish(false).unwrap();
    }
}

#[test]
fn tentative_writer_stays_read_only_across_retain_until_exact_confirmation() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(10))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    scan(&mut p, &a, false, 8);
    assert_eq!(p.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert!(a.is_writer_pending() && !a.is_writable());
    assert_eq!(p.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert_eq!(
        p.adopt_catalog_writer(&a).unwrap(),
        CatalogAdmission::WriterBusy
    );
    assert!(p
        .catalog_mutate(&a, 1, Mutation::Put, b"a/key", b"bad", false)
        .is_err());
    assert!(p
        .mutate(&table, 1, Mutation::Put, b"a/key", b"bad", false)
        .is_err());
    assert_eq!(
        p.catalog_get(&a, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    p.retain();
    let mut p = worker.resume_participant().unwrap();
    assert!(p.confirm_catalog_writer(&a, 2).is_err());
    p.confirm_catalog_writer(&a, 1).unwrap();
    p.confirm_catalog_writer(&a, 1).unwrap();
    assert!(a.is_writable() && !a.is_writer_pending());
    assert_eq!(
        p.stage_catalog_writer(&a, 2).unwrap(),
        Admission::AlreadyWritable
    );
    assert!(p.cancel_catalog_writer(&a, 1).is_err());
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/key", b"new", true)
        .unwrap();
    assert_eq!(finish(p)[0].value, Some(b"new".to_vec()));
}

#[test]
fn pending_alias_blocks_validation_even_without_observed_rows() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    p.capture_read_view().unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    assert_eq!(p.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert_eq!(p.seal_read_view().unwrap_err().kind, ErrorKind::InvalidUse);
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}

#[test]
fn canceling_partial_adoption_preserves_old_aliases_and_a_new_writer() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(10))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &table, &mut p, b"b/");
    p.catalog_get(&a, b"a/key").unwrap();
    scan(&mut p, &a, false, 8);
    publish(&db, &table, b"b/key", Some(b"foreign"), time(20));
    assert_eq!(p.stage_catalog_writer(&a, 1).unwrap(), Admission::Pending);
    assert_eq!(
        p.stage_catalog_writer(&b, 1).unwrap(),
        Admission::SnapshotChanged
    );
    p.cancel_catalog_writer(&a, 1).unwrap();
    p.cancel_catalog_writer(&a, 1).unwrap();
    assert!(!a.is_writable() && !a.is_writer_pending());
    assert!(p.stage_catalog_writer(&a, 1).is_err());
    assert!(p.confirm_catalog_writer(&a, 1).is_err());
    publish(&db, &table, b"a/key", Some(b"new"), time(30));
    let fresh = bind(&db, &table, &mut p, b"a/");
    p.stage_catalog_writer(&fresh, 2).unwrap();
    p.confirm_catalog_writer(&fresh, 2).unwrap();
    p.catalog_mutate(&fresh, 1, Mutation::Put, b"a/key", b"private", false)
        .unwrap();
    assert_eq!(
        p.catalog_get(&a, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    assert_eq!(p.catalog_get(&b, b"b/key").unwrap().value, None);
    assert_eq!(finish(p).len(), 1);
}

#[test]
fn canceled_scans_ignore_foreign_writers_while_other_aliases_keep_own_locks() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let b = bind(&db, &table, &mut p, b"b/");
    scan(&mut p, &a, false, 8);
    scan(&mut p, &b, false, 8);
    p.stage_catalog_writer(&a, 1).unwrap();
    p.stage_catalog_writer(&b, 1).unwrap();
    p.confirm_catalog_writer(&b, 1).unwrap();
    p.catalog_mutate(&b, 1, Mutation::Put, b"b/own", b"kept", true)
        .unwrap();
    p.cancel_catalog_writer(&a, 1).unwrap();
    std::thread::scope(|s| {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
        let (db, table) = (&db, &table);
        let other = s.spawn(move || {
            let mut w = db.worker().unwrap();
            let mut q = w.begin_participant(1).unwrap();
            q.mutate(table, 1, Mutation::Put, b"a/foreign", b"foreign", true)
                .unwrap();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            q.finish(false).unwrap();
        });
        ready_rx.recv().unwrap();
        assert_eq!(finish(p)[0].value, Some(b"kept".to_vec()));
        done_tx.send(()).unwrap();
        other.join().unwrap();
    });
}

#[test]
fn stale_cancellation_cannot_release_a_new_attempt_or_confirmed_writer() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    let other = bind(&db, &table, &mut p, b"a/");
    p.stage_catalog_writer(&a, 1).unwrap();
    assert_eq!(
        p.stage_catalog_writer(&other, 1).unwrap(),
        Admission::WriterBusy
    );
    p.cancel_catalog_writer(&a, 1).unwrap();
    p.stage_catalog_writer(&a, 2).unwrap();
    assert!(p.cancel_catalog_writer(&a, 1).is_err());
    assert!(p.confirm_catalog_writer(&a, 1).is_err());
    assert_eq!(
        p.adopt_catalog_writer(&other).unwrap(),
        CatalogAdmission::WriterBusy
    );
    p.confirm_catalog_writer(&a, 2).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/key", b"kept", false)
        .unwrap();
    assert!(p.cancel_catalog_writer(&a, 2).is_err());
    assert!(p.confirm_catalog_writer(&other, 1).is_err());
    p.lock().unwrap();
    p.validate().unwrap();
    assert!(p.cancel_catalog_writer(&a, 2).is_err());
    let stamp = p.timestamp().unwrap();
    assert_eq!(
        p.prepared_rows(stamp).unwrap()[0].value,
        Some(b"kept".to_vec())
    );
    p.install(stamp).unwrap();
    p.finish(false).unwrap();
}

#[test]
fn confirmation_after_publication_keeps_the_original_occ_dependency() {
    let (db, mut worker, table) = setup();
    worker
        .replay(&table, b"a/key", Some(b"old"), time(10))
        .unwrap();
    let mut p = worker.begin_participant(1).unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.catalog_get(&a, b"a/key").unwrap();
    p.stage_catalog_writer(&a, 1).unwrap();
    publish(&db, &table, b"a/key", Some(b"new"), time(20));
    p.confirm_catalog_writer(&a, 1).unwrap();
    p.catalog_mutate(&a, 1, Mutation::Put, b"a/own", b"private", false)
        .unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}

#[test]
fn cancellation_preserves_ordinary_read_dependencies() {
    let (db, mut worker, table) = setup();
    let mut p = worker.begin_participant(1).unwrap();
    p.get(&table, b"a/legacy").unwrap();
    let a = bind(&db, &table, &mut p, b"a/");
    p.stage_catalog_writer(&a, 1).unwrap();
    p.cancel_catalog_writer(&a, 1).unwrap();
    publish(&db, &table, b"a/legacy", Some(b"foreign"), time(10));
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}
