use super::*;
use turso_core::{LimboError, StepResult};

fn setup() -> (Database, Connection, Connection) {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let b = db.connect().unwrap();
    (db, a, b)
}
fn error(conn: &Connection, sql: &str, code: i32) {
    let error = conn.execute(sql).unwrap_err();
    assert_eq!(
        error.sqlite_extended_result_code(),
        code,
        "{sql}: {error:?}, storage: {:?}",
        conn.last_storage_error()
    );
}

// Same histories as the pinned SQLite reserved-lifecycle oracle. Multiple live
// statements and connections require this Rust lifecycle test.
#[test]
fn sql_fresh_immediate_retries_the_same_prepared_statement_after_busy() {
    let (_db, a, b) = setup();
    a.execute("BEGIN IMMEDIATE").unwrap();
    let mut begin = b.prepare("BEGIN IMMEDIATE").unwrap();
    // More retries than the backend's lane capacity expose leaked candidates.
    for _ in 0..12 {
        assert!(matches!(begin.step().unwrap(), StepResult::Busy));
        assert!(b.get_auto_commit());
    }
    a.execute("UPDATE t SET v=11 WHERE id=1; COMMIT").unwrap();
    assert!(matches!(begin.step().unwrap(), StepResult::Done));
    assert!(!b.get_auto_commit());
    drop(begin);
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    b.execute("COMMIT").unwrap();
    a.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn sql_immediate_refusal_keeps_existing_autocommit_reader_and_stale_code() {
    let (_db, a, b) = setup();
    let mut reader = b.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("BEGIN IMMEDIATE").unwrap();
    error(&b, "BEGIN IMMEDIATE", 5);
    assert!(b.get_auto_commit());
    a.execute("UPDATE t SET v=21 WHERE id=2; COMMIT").unwrap();
    error(&b, "BEGIN IMMEDIATE", 517);
    assert!(b.get_auto_commit());
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(reader);
    b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn sql_nested_immediate_reserves_before_nesting_error_and_reports_busy_first() {
    let (_db, a, b) = setup();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    a.execute("BEGIN IMMEDIATE").unwrap();
    error(&b, "BEGIN IMMEDIATE", 5);
    assert!(!b.get_auto_commit());
    a.execute("ROLLBACK").unwrap();
    error(&b, "BEGIN IMMEDIATE", 1);
    assert!(!b.get_auto_commit());
    error(&a, "BEGIN IMMEDIATE", 5);
    b.execute("ROLLBACK").unwrap();
    a.execute("BEGIN IMMEDIATE; COMMIT").unwrap();
}

#[test]
fn sql_immediate_promotes_an_unfinished_returning_writer_without_replaying_rows() {
    let (_db, a, b) = setup();
    for commit in [false, true] {
        let mut writer = b
            .prepare("INSERT INTO t VALUES(3,30) RETURNING id")
            .unwrap();
        assert!(matches!(writer.step().unwrap(), StepResult::Row));
        assert!(b.get_auto_commit());
        b.execute("BEGIN IMMEDIATE").unwrap();
        assert!(!b.get_auto_commit());
        error(&a, "BEGIN IMMEDIATE", 5);
        assert_eq!(
            query(&a, "SELECT count(*) FROM t WHERE id=3"),
            vec![vec![json!(0)]]
        );
        assert!(matches!(writer.step().unwrap(), StepResult::Done));
        drop(writer);
        b.execute(if commit { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        assert_eq!(
            query(&a, "SELECT count(*) FROM t WHERE id=3"),
            vec![vec![json!(i64::from(commit))]]
        );
    }
}

#[test]
fn sql_immediate_reservation_survives_savepoint_undo_and_refuses_zero_row_writes() {
    let (_db, a, b) = setup();
    a.execute("BEGIN IMMEDIATE; SAVEPOINT s; UPDATE t SET v=99; ROLLBACK TO s; RELEASE s")
        .unwrap();
    assert_eq!(
        query(&b, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(20)]]
    );
    b.execute("BEGIN").unwrap();
    assert!(matches!(
        b.execute("UPDATE t SET v=99 WHERE id=999"),
        Err(LimboError::Busy)
    ));
    assert!(!b.get_auto_commit());
    a.execute("COMMIT").unwrap();
    b.execute("UPDATE t SET v=11 WHERE id=1; COMMIT").unwrap();
    assert_eq!(
        query(&a, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
}

#[test]
fn sql_immediate_can_start_a_successor_while_a_completed_reader_remains_open() {
    let (_db, a, b) = setup();
    b.execute("BEGIN").unwrap();
    let mut reader = b.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    b.execute("COMMIT; BEGIN IMMEDIATE").unwrap();
    error(&a, "BEGIN IMMEDIATE", 5);
    b.execute("UPDATE t SET v=21 WHERE id=2; COMMIT").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 21);
    drop(reader);
    a.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn sql_namespaces_in_one_physical_table_have_independent_immediate_reservations() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let first = Database::new(cluster.clone(), 1, [1; 16]);
    let second = Database::new(cluster, 1, [2; 16]);
    for db in [&first, &second] {
        db.initialize().unwrap();
    }
    let a = first.connect().unwrap();
    let same = first.connect().unwrap();
    let b = second.connect().unwrap();
    a.execute("BEGIN IMMEDIATE").unwrap();
    b.execute("BEGIN IMMEDIATE").unwrap();
    error(&same, "BEGIN IMMEDIATE", 5);
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1); COMMIT")
        .unwrap();
    b.execute("CREATE TABLE t(v); INSERT INTO t VALUES(2); COMMIT")
        .unwrap();
    assert_eq!(query(&same, "SELECT v FROM t"), vec![vec![json!(1)]]);
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(2)]]);
}

#[test]
fn sql_dropping_an_empty_immediate_connection_releases_its_reservation() {
    let (_db, a, b) = setup();
    a.execute("BEGIN IMMEDIATE").unwrap();
    error(&b, "BEGIN IMMEDIATE", 5);
    drop(a);
    b.execute("BEGIN IMMEDIATE; COMMIT").unwrap();
}

#[test]
fn sql_unsupported_exclusive_preserves_an_existing_immediate_transaction() {
    let (_db, a, b) = setup();
    a.execute("BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    assert!(matches!(
        a.execute("BEGIN EXCLUSIVE"),
        Err(LimboError::InvalidArgument(_))
    ));
    assert!(!a.get_auto_commit());
    error(&b, "BEGIN IMMEDIATE", 5);
    a.execute("COMMIT").unwrap();
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_unknown_immediate_commit_resolves_once_and_keeps_the_connection_fenced() {
    let (db, a, b) = setup();
    a.execute("BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(a.execute("COMMIT").is_err());
    let error = a.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    b.execute("BEGIN IMMEDIATE; UPDATE t SET v=12 WHERE id=1; COMMIT")
        .unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(a.execute("BEGIN IMMEDIATE").is_err());
    assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(12)]]
    );
}
