//! Connection-wide failure fences also govern SQL that never reads Mako rows.
use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn fixture() -> (Database, Connection) {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(0); CREATE TEMP TABLE scratch(v); INSERT INTO scratch VALUES(1),(2),(3)").unwrap();
    (db, conn)
}

fn lose_commit(conn: &Connection) -> TransactionId {
    conn.execute("UPDATE t SET v=v+1").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    error.transaction_id().unwrap()
}

fn assert_identity(conn: &Connection, id: TransactionId) {
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
}

#[test]
fn sql_unknown_commit_blocks_constant_and_private_preparation() {
    let (db, conn) = fixture();
    conn.execute("BEGIN; UPDATE scratch SET v=v+10").unwrap();
    let id = lose_commit(&conn);
    for sql in [
        "SELECT 1",
        "SELECT * FROM temp.scratch",
        "INSERT INTO temp.scratch VALUES(4)",
        "PRAGMA temp.user_version",
        "ROLLBACK",
    ] {
        assert!(conn.prepare(sql).is_err(), "unfenced preparation: {sql}");
        assert_identity(&conn, id);
    }
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.prepare("SELECT 1").is_err());
    assert_identity(&conn, id);
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_unknown_commit_blocks_already_prepared_private_and_constant_steps() {
    let (db, conn) = fixture();
    let mut constant = conn.prepare("SELECT 1").unwrap();
    let mut private = conn.prepare("INSERT INTO temp.scratch VALUES(4)").unwrap();
    conn.execute("BEGIN").unwrap();
    let id = lose_commit(&conn);
    for statement in [&mut constant, &mut private] {
        assert!(statement.step().is_err());
        assert_identity(&conn, id);
        let _ = statement.reset();
        assert_identity(&conn, id);
        assert!(statement.step().is_err());
    }
    drop(constant);
    drop(private);
    assert_identity(&conn, id);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_unknown_commit_blocks_retained_private_cursor_after_resolution() {
    let (db, conn) = fixture();
    conn.execute("BEGIN").unwrap();
    let mut cursor = conn.prepare("SELECT v FROM temp.scratch").unwrap();
    assert!(matches!(cursor.step().unwrap(), StepResult::Row));
    assert_eq!(cursor.row().unwrap().get::<i64>(0).unwrap(), 1);
    let id = lose_commit(&conn);
    assert!(cursor.step().is_err());
    assert_identity(&conn, id);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(cursor.step().is_err());
    let _ = cursor.reset();
    drop(cursor);
    assert_identity(&conn, id);
    assert!(conn.prepare("SELECT 1").is_err());
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}

fn lazy_health(policy: JournalPolicy) {
    let (db, aux, _) = catalog_handles::fixture(policy);
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(10); ATTACH 'aux' AS aux; CREATE TABLE aux.t(v); INSERT INTO aux.t VALUES(20); BEGIN; SAVEPOINT before_aux; UPDATE aux.t SET v=21").unwrap();
    let mut constant = conn.prepare("SELECT 1 UNION ALL SELECT 2").unwrap();
    assert!(matches!(constant.step().unwrap(), StepResult::Row));
    db.connect().unwrap().execute("UPDATE t SET v=30").unwrap();
    assert!(matches!(constant.step().unwrap(), StepResult::Row));
    assert!(matches!(constant.step().unwrap(), StepResult::Done));
    assert_eq!(query(&conn, "SELECT v FROM main.t"), vec![vec![json!(30)]]);
    assert_eq!(query(&conn, "SELECT v FROM aux.t"), vec![vec![json!(21)]]);
    conn.execute("ROLLBACK TO before_aux; RELEASE before_aux; COMMIT")
        .unwrap();
    assert_eq!(
        query(&aux.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(20)]]
    );
}

#[test]
fn sql_connection_health_preserves_lazy_catalogs_and_savepoints_in_delete_mode() {
    lazy_health(JournalPolicy::Rollback);
}

#[test]
fn sql_connection_health_preserves_lazy_catalogs_and_savepoints_in_wal_mode() {
    lazy_health(JournalPolicy::Wal);
}

#[test]
fn sql_unknown_commit_rejects_query_and_consumed_statements() {
    let (db, conn) = fixture();
    assert!(conn.query("SELECT 1").unwrap().is_some());
    assert!(conn.consume_stmt("SELECT 1; SELECT 2").unwrap().is_some());
    conn.execute("BEGIN").unwrap();
    let id = lose_commit(&conn);
    for resolved in [false, true] {
        if resolved {
            assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        }
        for sql in [
            "SELECT 1",
            "SELECT v FROM temp.scratch",
            "PRAGMA temp.user_version",
        ] {
            assert!(conn.query(sql).is_err(), "unfenced query: {sql}");
            assert_identity(&conn, id);
            assert!(conn.consume_stmt(sql).is_err(), "unfenced consume: {sql}");
            assert_identity(&conn, id);
        }
    }
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_unknown_commit_pragmas_cannot_change_settings_before_rejection() {
    let (db, conn) = fixture();
    assert!(!conn.get_query_only());
    assert!(!conn.defer_foreign_keys());
    conn.execute("BEGIN").unwrap();
    let id = lose_commit(&conn);
    for resolved in [false, true] {
        if resolved {
            assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        }
        for sql in ["PRAGMA query_only=ON", "PRAGMA defer_foreign_keys=ON"] {
            assert!(conn.execute(sql).is_err(), "unfenced execute: {sql}");
            assert!(
                !conn.get_query_only(),
                "failed SQL changed query_only: {sql}"
            );
            assert!(
                !conn.defer_foreign_keys(),
                "failed SQL changed defer_foreign_keys: {sql}"
            );
            assert_identity(&conn, id);
        }
    }
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_unknown_commit_batch_pragmas_cannot_change_settings_before_rejection() {
    let (db, conn) = fixture();
    assert!(!conn.get_query_only());
    assert!(!conn.defer_foreign_keys());
    conn.execute("BEGIN").unwrap();
    let id = lose_commit(&conn);
    for resolved in [false, true] {
        if resolved {
            assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        }
        assert!(conn
            .prepare_execute_batch("PRAGMA defer_foreign_keys=ON; PRAGMA query_only=ON")
            .is_err());
        assert!(!conn.get_query_only(), "failed batch changed query_only");
        assert!(
            !conn.defer_foreign_keys(),
            "failed batch changed defer_foreign_keys"
        );
        assert_identity(&conn, id);
    }
    drop(conn);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(1)]]
    );
}
