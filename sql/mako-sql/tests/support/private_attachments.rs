//! Private ATTACH histories checked against pinned SQLite.
use super::attachment_matrix::replay_fixture;
use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn replay(name: &str) {
    replay_fixture(
        include_str!("../fixtures/private_attachment_histories.json"),
        name,
    );
}

#[test]
fn sqlite_private_transaction_and_schema() {
    replay("private-transaction-and-schema");
}

#[test]
fn sqlite_attach_after_savepoint() {
    replay("attach-after-savepoint");
}

#[test]
fn sqlite_readonly_parent_private_writes() {
    replay("readonly-parent-private-writes");
}

#[test]
fn sqlite_empty_name_private_attachment() {
    replay("empty-name-private-attachment");
}

#[test]
fn sqlite_memory_journal_mode() {
    replay("memory-journal-mode");
}

#[test]
fn sqlite_private_read_keeps_main_lazy_delete() {
    replay("private-read-keeps-main-lazy-delete");
}

#[test]
fn sqlite_private_write_keeps_main_lazy_delete() {
    replay("private-write-keeps-main-lazy-delete");
}

#[test]
fn sqlite_private_pragma_keeps_main_lazy_delete() {
    replay("private-pragma-keeps-main-lazy-delete");
}

#[test]
fn sqlite_private_schema_keeps_main_lazy_delete() {
    replay("private-schema-keeps-main-lazy-delete");
}

#[test]
fn sqlite_temp_keeps_main_lazy_delete() {
    replay("temp-keeps-main-lazy-delete");
}

#[test]
fn sqlite_private_read_keeps_main_lazy_wal() {
    replay("private-read-keeps-main-lazy-wal");
}

#[test]
fn sqlite_private_write_keeps_main_lazy_wal() {
    replay("private-write-keeps-main-lazy-wal");
}

#[test]
fn sqlite_private_pragma_keeps_main_lazy_wal() {
    replay("private-pragma-keeps-main-lazy-wal");
}

#[test]
fn sqlite_private_schema_keeps_main_lazy_wal() {
    replay("private-schema-keeps-main-lazy-wal");
}

#[test]
fn sqlite_temp_keeps_main_lazy_wal() {
    replay("temp-keeps-main-lazy-wal");
}

#[test]
fn sqlite_mixed_private_persistent_global_undo() {
    replay("mixed-private-persistent-global-undo");
}

#[test]
fn sqlite_private_detach_and_reused_slot() {
    replay("private-detach-and-reused-slot");
}

#[test]
fn sqlite_private_readonly_main_temp_distinction() {
    replay("private-readonly-main-temp-distinction");
}

#[test]
fn sqlite_private_memory_journal_and_transaction() {
    replay("private-memory-journal-and-transaction");
}

#[test]
fn sqlite_private_temporary_journal_and_transaction() {
    replay("private-temporary-journal-and-transaction");
}

#[test]
fn sqlite_unqualified_journal_mode_selects_all_catalogs() {
    replay("unqualified-journal-mode-selects-all-catalogs");
}

#[test]
fn sqlite_unqualified_wal_two_persistent_catalogs() {
    replay_fixture(
        include_str!("../fixtures/attachment_journal_histories.json"),
        "unqualified-wal-two-persistent-catalogs",
    );
}

#[test]
fn sqlite_later_main_busy_keeps_earlier_aux_transition() {
    replay_fixture(
        include_str!("../fixtures/attachment_journal_histories.json"),
        "later-main-busy-keeps-earlier-aux-transition",
    );
}

#[test]
fn sqlite_earlier_aux_busy_keeps_main_unchanged() {
    replay_fixture(
        include_str!("../fixtures/attachment_journal_histories.json"),
        "earlier-aux-busy-keeps-main-unchanged",
    );
}

#[test]
fn sqlite_private_mode_change_survives_earlier_aux_busy() {
    replay_fixture(
        include_str!("../fixtures/attachment_journal_histories.json"),
        "private-mode-change-survives-earlier-aux-busy",
    );
}

#[test]
fn sql_private_cursors_and_catalogs_stay_fenced_after_unknown_shared_commit() {
    let (db, aux, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = db.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; ATTACH ':memory:' AS mem; ATTACH '' AS scratch; CREATE TABLE main.t(v); CREATE TABLE aux.t(v); CREATE TABLE mem.t(v); CREATE TABLE scratch.t(v); INSERT INTO mem.t VALUES(1),(2); BEGIN; INSERT INTO main.t VALUES(10); INSERT INTO aux.t VALUES(20); INSERT INTO scratch.t VALUES(30)").unwrap();
    let mut cursor = conn.prepare("SELECT * FROM mem.t").unwrap();
    assert!(matches!(cursor.step().unwrap(), StepResult::Row));
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert!(cursor.step().is_err());
    for sql in [
        "SELECT 1",
        "SELECT * FROM mem.t",
        "SELECT * FROM scratch.t",
        "DETACH mem",
        "ROLLBACK",
    ] {
        assert!(conn.execute(sql).is_err(), "{sql}");
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(cursor.step().is_err());
    let _ = cursor.reset();
    drop(cursor);
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert!(conn.prepare("SELECT * FROM scratch.t").is_err());
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(10)]]
    );
    assert_eq!(
        query(&aux.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(20)]]
    );
}

#[test]
fn sql_unknown_shared_journal_commit_resolves_both_headers_without_replay() {
    let (db, aux, _) = catalog_handles::fixture(JournalPolicy::Rollback);
    let conn = db.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; ATTACH ':memory:' AS mem; CREATE TABLE mem.t(v)")
        .unwrap();
    let mut journal = conn.prepare("PRAGMA journal_mode=WAL").unwrap();
    // The result row retains both headers. A lost reply must belong to the
    // single final decision, after all preparation and admission work.
    assert!(matches!(journal.step().unwrap(), StepResult::Row));
    for catalog in [&db, &aux] {
        assert_eq!(
            catalog
                .connect()
                .unwrap()
                .execute("PRAGMA journal_mode")
                .unwrap_err()
                .sqlite_result_code(),
            5
        );
    }
    mako_kv::runtime::drop_next_commit_reply();
    assert!(journal.step().is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(aux.resolve(id).unwrap(), Outcome::Commit);
    for sql in [
        "PRAGMA journal_mode=WAL",
        "SELECT * FROM mem.t",
        "SELECT 1",
        "ROLLBACK",
    ] {
        assert!(conn.execute(sql).is_err(), "{sql}");
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    assert_eq!(
        query(&db.connect().unwrap(), "PRAGMA journal_mode"),
        vec![vec![json!("wal")]]
    );
    assert_eq!(
        query(&aux.connect().unwrap(), "PRAGMA journal_mode"),
        vec![vec![json!("wal")]]
    );
}

#[test]
fn sql_private_attachment_names_are_exact_and_connections_own_distinct_data() {
    let db = database();
    let conn = db.connect().unwrap();
    let peer = db.connect().unwrap();
    for path in [":memory:ordinary", ":memory:.db", "unconfigured.db"] {
        assert!(conn
            .execute(format!("ATTACH '{path}' AS rejected"))
            .is_err());
    }
    for (c, value) in [(&conn, 1), (&peer, 2)] {
        c.execute(format!("ATTACH ':memory:' AS mem; ATTACH '' AS scratch; CREATE TABLE mem.t(v); INSERT INTO mem.t VALUES({value}); CREATE TABLE scratch.t(v); INSERT INTO scratch.t VALUES({value})")).unwrap();
    }
    assert_eq!(query(&conn, "SELECT v FROM mem.t"), vec![vec![json!(1)]]);
    assert_eq!(query(&peer, "SELECT v FROM mem.t"), vec![vec![json!(2)]]);
    conn.execute("DETACH mem; ATTACH ':memory:' AS mem")
        .unwrap();
    assert!(query(&conn, "SELECT name FROM mem.sqlite_schema").is_empty());
    assert_eq!(
        query(&conn, "SELECT v FROM scratch.t"),
        vec![vec![json!(1)]]
    );
    drop(conn);
    assert_eq!(
        query(&peer, "SELECT v FROM scratch.t"),
        vec![vec![json!(2)]]
    );
    assert!(db
        .connect()
        .unwrap()
        .prepare("SELECT * FROM mem.t")
        .is_err());
}

#[test]
fn sql_persistent_schema_probe_preserves_private_ddl_and_reused_alias_reprepares() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("ATTACH ':memory:' AS mem; CREATE TABLE mem.kept(v); INSERT INTO mem.kept VALUES(1); BEGIN; UPDATE mem.kept SET v=2; CREATE TABLE mem.transient(v); INSERT INTO mem.transient VALUES(3)").unwrap();
    let peer = db.connect().unwrap();
    peer.execute("CREATE TABLE late(v); INSERT INTO late VALUES(4)")
        .unwrap();
    let mut statement = conn.prepare("SELECT v FROM main.late").unwrap();
    peer.execute("UPDATE late SET v=5").unwrap();
    assert!(matches!(statement.step().unwrap(), StepResult::Row));
    assert_eq!(statement.row().unwrap().get::<i64>(0).unwrap(), 5);
    assert!(matches!(statement.step().unwrap(), StepResult::Done));
    assert_eq!(query(&conn, "SELECT v FROM mem.kept"), vec![vec![json!(2)]]);
    assert_eq!(
        query(&conn, "SELECT v FROM mem.transient"),
        vec![vec![json!(3)]]
    );
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT v FROM mem.kept"), vec![vec![json!(1)]]);
    assert!(conn.prepare("SELECT * FROM mem.transient").is_err());
    let mut cached = conn.prepare("SELECT v FROM mem.kept").unwrap();
    conn.execute("DETACH mem; ATTACH ':memory:' AS mem; CREATE TABLE mem.kept(v); INSERT INTO mem.kept VALUES(9)").unwrap();
    assert!(matches!(cached.step().unwrap(), StepResult::Row));
    assert_eq!(cached.row().unwrap().get::<i64>(0).unwrap(), 9);
    assert!(matches!(cached.step().unwrap(), StepResult::Done));
}
