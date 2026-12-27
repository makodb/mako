use mako_storage_api::{self as api, conformance::catalog_aliases as cases};
fn database() -> (tempfile::TempDir, api::Database) {
    let directory = tempfile::tempdir().unwrap();
    let db = mako_storage_rocksdb::database(directory.path(), 1, true).unwrap();
    (directory, db)
}
macro_rules! case {
    ($name:ident) => {
        #[test]
        fn $name() {
            let (_dir, db) = database();
            cases::$name(&db);
        }
    };
}
case!(stale_alias_and_fresh_writer);
case!(tentative_cancellation_and_retain);
case!(private_scans_and_original_dependencies);
case!(foreign_frames_and_scoped_argument_refusals);
case!(pending_completion_and_rollback);
case!(legacy_and_alias_conflict_domains);
case!(journal_ids_and_independent_tables);
case!(aliases_release_pin_capacity);
#[test]
fn foreign_databases() {
    let (_dir, db) = database();
    let (_other_dir, other) = database();
    cases::foreign_databases(&db, &other);
}
#[test]
fn declared_table_ids_remain_bound_across_catalog_alias_mutations_and_reopen() {
    let (dir, db) = database();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 41 }).unwrap();
    let view = db.capture_catalog_read_view(&table, b"a/").unwrap();
    let mut p = worker.begin_participant(0).unwrap();
    let alias = p.bind_catalog_view(view).unwrap();
    p.stage_catalog_writer(&alias, 1).unwrap();
    p.confirm_catalog_writer(&alias, 1).unwrap();
    assert_eq!(
        p.catalog_mutate(&alias, 42, api::Mutation::Put, b"a/no", b"bad", false)
            .unwrap_err()
            .kind,
        api::ErrorKind::InvalidUse
    );
    p.catalog_mutate(&alias, 41, api::Mutation::Put, b"a/key", b"kept", false)
        .unwrap();
    p.lock().unwrap();
    p.validate().unwrap();
    let stamp = p.timestamp().unwrap();
    let time = sto_core::clock::distributed::CommitTime::new(
        stamp,
        sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
    );
    assert_eq!(p.prepared_rows(time).unwrap()[0].table, 41);
    p.install(stamp).unwrap();
    p.finish(true).unwrap();
    drop(alias);
    drop(table);
    drop(worker);
    drop(db);
    let db = mako_storage_rocksdb::database(dir.path(), 1, true).unwrap();
    let mut worker = db.worker().unwrap();
    let table = worker.create_table(api::TableConfig { id: 41 }).unwrap();
    let mut p = worker.begin_participant(0).unwrap();
    assert_eq!(
        p.get(&table, b"a/key").unwrap().value,
        Some(b"kept".to_vec())
    );
    assert_eq!(p.get(&table, b"a/no").unwrap().value, None);
    p.finish(false).unwrap();
}
