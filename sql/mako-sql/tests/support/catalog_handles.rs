//! Shared-owner provider histories. Frontend ATTACH preparation is separate.
use super::*;
use mako_sql::JournalPolicy;
use turso_core::storage::logical::{
    Catalog, Cookie, IOResult, IOResultOr, ReservationMode, Session,
};

fn done<T>(result: IOResultOr<T>) -> T {
    match result.unwrap() {
        IOResult::Done(value) => value,
        IOResult::IO(_) => panic!("synchronous Mako provider yielded"),
    }
}
pub(super) fn read(catalog: &dyn Catalog) -> i64 {
    done(catalog.begin(false));
    done(catalog.read_cookie(Cookie::UserVersion))
}
pub(super) fn write(catalog: &dyn Catalog, value: i64) {
    done(catalog.begin(true));
    done(catalog.write_cookie(Cookie::UserVersion, value));
}
pub(super) fn commit(owner: &dyn Session, keep: bool) {
    owner.prepare_commit().unwrap();
    done(owner.commit(keep));
}
pub(super) fn fixture(policy: JournalPolicy) -> (Database, Database, Database) {
    let cluster: Arc<dyn Backend> = Arc::new(support::Cluster::new_sql_tables());
    let main = Database::new(cluster.clone(), 1, [7; 16]);
    let aux = Database::new(cluster.clone(), 2, [8; 16]);
    let later = Database::new(cluster, 1, [9; 16]);
    for database in [&main, &aux, &later] {
        database.initialize_with_policy(policy).unwrap();
    }
    let main = main
        .clone()
        .with_catalog("self", &main)
        .unwrap()
        .with_catalog("aux", &aux)
        .unwrap()
        .with_catalog("later", &later)
        .unwrap();
    (main, aux, later)
}
pub(super) fn visible(database: &Database, expected: i64) {
    let conn = database.connect().unwrap();
    assert_eq!(
        query(&conn, "PRAGMA user_version"),
        vec![vec![json!(expected)]]
    );
}

#[test]
fn sql_catalog_handles_share_atomic_completion_and_global_savepoints() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    let before = main.savepoint().unwrap();
    write(main.as_ref(), 10);
    write(aux.as_ref(), 20);
    let inside = main.savepoint().unwrap();
    write(main.as_ref(), 11);
    write(aux.as_ref(), 21);
    main.rollback_to(inside).unwrap();
    assert_eq!(read(main.as_ref()), 10);
    assert_eq!(read(aux.as_ref()), 20);
    main.release(before).unwrap();
    commit(main.as_ref(), false);
    visible(&database, 10);
    visible(&auxiliary, 20);
    write(aux.as_ref(), 22);
    write(main.as_ref(), 12);
    main.rollback(false).unwrap();
    visible(&database, 10);
    visible(&auxiliary, 20);
}

#[test]
fn sql_catalog_handles_capture_lazily_and_duplicate_aliases_stay_distinct() {
    let (database, _, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let duplicate = conn.catalog_handle_for_test("self").unwrap();
    assert_eq!(read(main.as_ref()), 0);
    let peer = database.connect().unwrap();
    peer.execute("PRAGMA user_version=20").unwrap();
    assert_eq!(read(duplicate.as_ref()), 20);
    assert_eq!(read(main.as_ref()), 0);
    assert!(main.begin(true).is_err());
    write(duplicate.as_ref(), 21);
    assert_eq!(read(main.as_ref()), 0);
    assert_eq!(read(duplicate.as_ref()), 21);
    commit(main.as_ref(), false);
    visible(&database, 21);
}

#[test]
fn sql_catalog_handles_continue_all_old_views_before_adding_a_new_catalog() {
    let (database, auxiliary, later_database) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    write(main.as_ref(), 10);
    write(aux.as_ref(), 20);
    commit(main.as_ref(), true);
    auxiliary
        .connect()
        .unwrap()
        .execute("PRAGMA user_version=99")
        .unwrap();
    later_database
        .connect()
        .unwrap()
        .execute("PRAGMA user_version=30")
        .unwrap();
    let later = conn.catalog_handle_for_test("later").unwrap();
    assert_eq!(read(later.as_ref()), 30);
    assert_eq!(read(aux.as_ref()), 20);
    assert_eq!(read(main.as_ref()), 10);
    write(main.as_ref(), 11);
    commit(main.as_ref(), true);
    assert_eq!(read(aux.as_ref()), 20);
    assert!(aux.begin(true).is_err());
    write(later.as_ref(), 31);
    commit(main.as_ref(), false);
    visible(&database, 11);
    visible(&auxiliary, 99);
    visible(&later_database, 31);
}

#[test]
fn sql_catalog_handles_prepare_excludes_readers_of_every_written_catalog() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Rollback);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    let foreign = auxiliary.connect().unwrap();
    foreign.execute("BEGIN").unwrap();
    assert_eq!(query(&foreign, "PRAGMA user_version"), vec![vec![json!(0)]]);
    write(main.as_ref(), 10);
    write(aux.as_ref(), 20);
    assert!(main.prepare_commit().is_err());
    assert_eq!(read(main.as_ref()), 10);
    assert_eq!(read(aux.as_ref()), 20);
    foreign.execute("ROLLBACK").unwrap();
    commit(main.as_ref(), false);
    visible(&database, 10);
    visible(&auxiliary, 20);
}

#[test]
fn sql_catalog_handles_explicit_begin_reserves_duplicate_physical_aliases() {
    let (database, _, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let _duplicate = conn.catalog_handle_for_test("self").unwrap();
    assert!(main.reserve(ReservationMode::Immediate).is_err());
    main.rollback(false).unwrap();
    database
        .connect()
        .unwrap()
        .execute("PRAGMA user_version=10")
        .unwrap();
    visible(&database, 10);
}

#[test]
fn sql_catalog_handles_lost_commit_keeps_one_identity_and_fences_every_handle() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    write(main.as_ref(), 10);
    write(aux.as_ref(), 20);
    main.prepare_commit().unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(main.commit(true).is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert_eq!(database.resolve(id).unwrap(), Outcome::Commit);
    assert!(main.read_cookie(Cookie::UserVersion).is_err());
    assert!(aux.read_cookie(Cookie::UserVersion).is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    visible(&database, 10);
    visible(&auxiliary, 20);
}

#[test]
fn sql_catalog_handles_restore_each_materialized_format_after_rollback_to() {
    let (database, auxiliary, _) = fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    assert_eq!(main.page_size(Some(8192)).unwrap(), 8192);
    assert_eq!(aux.page_size(Some(16384)).unwrap(), 16384);
    let mark = main.savepoint().unwrap();
    write(main.as_ref(), 10);
    write(aux.as_ref(), 20);
    main.rollback_to(mark).unwrap();
    assert_eq!(read(main.as_ref()), 0);
    assert_eq!(read(aux.as_ref()), 0);
    commit(main.as_ref(), false);
    assert_eq!(
        query(&database.connect().unwrap(), "PRAGMA page_size"),
        vec![vec![json!(8192)]]
    );
    assert_eq!(
        query(&auxiliary.connect().unwrap(), "PRAGMA page_size"),
        vec![vec![json!(16384)]]
    );
}

#[test]
fn sql_catalog_handles_journal_dirty_precedence_belongs_to_the_selected_alias() {
    use turso_core::storage::logical::JournalContext;
    let (database, _, _) = fixture(JournalPolicy::Rollback);
    database
        .connect()
        .unwrap()
        .execute("PRAGMA journal_mode=WAL")
        .unwrap();
    let conn = database.connect().unwrap();
    let main = conn.logical_owner_for_test();
    let aux = conn.catalog_handle_for_test("aux").unwrap();
    assert_eq!(read(aux.as_ref()), 0);
    write(main.as_ref(), 10);
    let context = || JournalContext {
        continuing: false,
        pending: None,
        can_change_class: false,
    };
    assert_eq!(
        aux.journal_mode(Some("memory"), &mut context())
            .unwrap()
            .mode,
        "memory"
    );
    assert_eq!(
        main.journal_mode(Some("off"), &mut context()).unwrap().mode,
        "wal"
    );
    // Dirty history survives savepoint undo, but only for the written alias.
    let mark = main.savepoint().unwrap();
    write(aux.as_ref(), 20);
    main.rollback_to(mark).unwrap();
    assert_eq!(read(aux.as_ref()), 0);
    assert_eq!(
        aux.journal_mode(Some("persist"), &mut context())
            .unwrap()
            .mode,
        "memory"
    );
    main.rollback(false).unwrap();
    assert_eq!(
        aux.journal_mode(None, &mut context()).unwrap().mode,
        "memory"
    );
    visible(&database, 0);
}
