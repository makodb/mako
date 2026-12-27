use super::*;
use mako_sql::JournalPolicy;
use turso_core::StepResult;

fn setup() -> (Database, Connection, Connection, Connection) {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let b = db.connect().unwrap();
    let c = db.connect().unwrap();
    (db, a, b, c)
}
fn code(conn: &Connection, sql: &str, expected: i32) {
    let error = conn.execute(sql).unwrap_err();
    assert_eq!(
        error.sqlite_extended_result_code(),
        expected,
        "{sql}: {error:?}, storage={:?}",
        conn.last_storage_error()
    );
}

#[test]
fn sql_rollback_policy_survives_new_handles_and_both_engine_restarts() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
        .unwrap();
    let other = Database::new(cluster.clone(), 1, [7; 16]);
    other.initialize().unwrap();
    assert_eq!(
        query(&other.connect().unwrap(), "PRAGMA journal_mode"),
        vec![vec![json!("delete")]]
    );
    assert!(other.initialize_with_policy(JournalPolicy::Wal).is_err());
    for sql in [
        "PRAGMA journal_mode",
        "PRAGMA journal_mode=DELETE",
        "PRAGMA journal_mode=unknown_policy",
    ] {
        assert_eq!(query(&a, sql), vec![vec![json!("delete")]]);
    }
    drop(a);
    drop(other);
    drop(db);
    let cluster = Arc::try_unwrap(cluster).ok().unwrap();
    let cluster = Arc::new(cluster.reopen());
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize().unwrap();
    let a = db.connect().unwrap();
    assert_eq!(
        query(&a, "PRAGMA journal_mode"),
        vec![vec![json!("delete")]]
    );
    assert_eq!(query(&a, "SELECT v FROM t"), vec![vec![json!(10)]]);
}

#[test]
fn sql_rollback_empty_and_undone_writers_keep_pending_exclusion_on_commit_busy() {
    let (_db, a, b, c) = setup();
    for begin in [
        "BEGIN IMMEDIATE",
        "BEGIN; UPDATE t SET v=11 WHERE id=99",
        "BEGIN; DELETE FROM t WHERE id=99",
        "BEGIN; UPDATE t SET v=10 WHERE id=1",
        "BEGIN; SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; ROLLBACK TO s; RELEASE s",
    ] {
        a.execute(begin).unwrap();
        b.execute("BEGIN; SELECT * FROM t").unwrap();
        code(&c, "BEGIN IMMEDIATE", 5);
        code(&a, "COMMIT", 5);
        assert!(!a.get_auto_commit());
        assert!(a.is_in_write_tx());
        code(&c, "SELECT * FROM t", 5);
        assert_eq!(
            query(&b, "SELECT v FROM t ORDER BY id"),
            vec![vec![json!(10)], vec![json!(20)]]
        );
        b.execute("ROLLBACK").unwrap();
        a.execute("COMMIT").unwrap();
        assert!(a.get_auto_commit());
        assert_eq!(
            query(&c, "SELECT v FROM t ORDER BY id"),
            vec![vec![json!(10)], vec![json!(20)]]
        );
    }
}

#[test]
fn sql_rollback_fresh_exclusive_busy_releases_each_candidate_and_retries_same_statement() {
    let (_db, a, b, c) = setup();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    let mut begin = a.prepare("BEGIN EXCLUSIVE").unwrap();
    for _ in 0..12 {
        assert!(matches!(begin.step().unwrap(), StepResult::Busy));
        assert!(a.get_auto_commit());
        assert_eq!(query(&c, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
    }
    b.execute("ROLLBACK").unwrap();
    assert!(matches!(begin.step().unwrap(), StepResult::Done));
    drop(begin);
    assert!(!a.get_auto_commit());
    code(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK").unwrap();
    assert_eq!(query(&c, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

#[test]
fn sql_rollback_existing_reader_exclusive_busy_keeps_pending_until_reader_finishes() {
    let (_db, a, b, c) = setup();
    for finish in ["COMMIT", "ROLLBACK"] {
        a.execute("BEGIN; SAVEPOINT pending_reader").unwrap();
        let mut reader = a.prepare("SELECT v FROM t ORDER BY id").unwrap();
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        b.execute("BEGIN; SELECT * FROM t").unwrap();
        code(&a, "BEGIN EXCLUSIVE", 5);
        assert!(!a.get_auto_commit());
        assert!(!a.is_in_write_tx());
        code(&c, "SELECT * FROM t", 5);
        a.execute("ROLLBACK TO pending_reader").unwrap();
        code(&c, "SELECT * FROM t", 5);
        a.execute(finish).unwrap();
        assert!(a.get_auto_commit());
        code(&c, "SELECT * FROM t", 5);
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
        drop(reader);
        assert_eq!(query(&c, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
        b.execute("ROLLBACK").unwrap();
    }
    a.execute("BEGIN; SELECT * FROM t").unwrap();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    code(&a, "BEGIN EXCLUSIVE", 5);
    code(&c, "SELECT * FROM t", 5);
    a.execute("COMMIT").unwrap();
    assert_eq!(query(&c, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
    b.execute("ROLLBACK").unwrap();
}

#[test]
fn sql_rollback_outer_release_busy_preserves_savepoints_and_private_effects() {
    let (_db, a, b, c) = setup();
    a.execute("SAVEPOINT outer; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    code(&a, "RELEASE outer", 5);
    assert!(!a.get_auto_commit());
    assert_eq!(
        query(&a, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    code(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK TO outer; UPDATE t SET v=21 WHERE id=2")
        .unwrap();
    b.execute("ROLLBACK").unwrap();
    a.execute("RELEASE outer").unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(21)]]
    );
}

#[test]
fn sql_rollback_autocommit_returning_busy_rolls_back_before_caller_restart() {
    let (_db, a, b, c) = setup();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    let mut writer = a
        .prepare("INSERT INTO t VALUES(3,30) RETURNING id")
        .unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    assert!(matches!(writer.step().unwrap(), StepResult::Busy));
    assert!(a.get_auto_commit());
    assert!(!a.is_in_write_tx());
    assert_eq!(
        query(&c, "SELECT count(*) FROM t WHERE id=3"),
        vec![vec![json!(0)]]
    );
    b.execute("ROLLBACK").unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    assert!(matches!(writer.step().unwrap(), StepResult::Done));
    drop(writer);
    assert_eq!(
        query(&c, "SELECT v FROM t WHERE id=3"),
        vec![vec![json!(30)]]
    );
}

#[test]
fn sql_rollback_completed_reader_exemption_survives_pending_exclusive_and_rollback() {
    let (_db, a, b, c) = setup();
    a.execute("BEGIN").unwrap();
    let mut reader = a.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("COMMIT").unwrap();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    code(&a, "BEGIN EXCLUSIVE", 5);
    assert!(a.get_auto_commit());
    code(&c, "SELECT * FROM t", 5);
    b.execute("ROLLBACK").unwrap();
    a.execute("BEGIN EXCLUSIVE; SAVEPOINT s; UPDATE t SET v=99; ROLLBACK TO s; RELEASE s")
        .unwrap();
    code(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(20)]]
    );
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(reader);
}

#[test]
fn sql_rollback_nested_exclusive_does_not_strengthen_an_existing_writer() {
    let (_db, a, b, _c) = setup();
    a.execute("BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    code(&a, "BEGIN EXCLUSIVE", 1);
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(10)]]
    );
    a.execute("COMMIT").unwrap();
    let mut writer = a
        .prepare("INSERT INTO t VALUES(3,30) RETURNING id")
        .unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    a.execute("BEGIN EXCLUSIVE").unwrap();
    assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
    assert!(matches!(writer.step().unwrap(), StepResult::Done));
    drop(writer);
    a.execute("COMMIT").unwrap();
}

#[test]
fn sql_rollback_ordinary_writers_reserve_before_even_zero_row_statements() {
    let (_db, a, b, c) = setup();
    a.execute("BEGIN; UPDATE t SET v=11 WHERE id=1").unwrap();
    b.execute("BEGIN").unwrap();
    for sql in [
        "UPDATE t SET v=99 WHERE id=999",
        "DELETE FROM t WHERE id=999",
        "UPDATE t SET v=21 WHERE id=2",
    ] {
        code(&b, sql, 5);
        assert!(!b.get_auto_commit());
        assert!(!b.is_in_write_tx());
    }
    assert_eq!(
        query(&c, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(10)]]
    );
    a.execute("ROLLBACK").unwrap();
    b.execute("UPDATE t SET v=21 WHERE id=2; COMMIT").unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(21)]]
    );
}

#[test]
fn sql_rollback_exclusion_and_policy_are_scoped_to_the_database_namespace() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let rollback = Database::new(cluster.clone(), 1, [7; 16]);
    let wal = Database::new(cluster, 1, [8; 16]);
    rollback
        .initialize_with_policy(JournalPolicy::Rollback)
        .unwrap();
    wal.initialize().unwrap();
    let a = rollback.connect().unwrap();
    let same = rollback.connect().unwrap();
    let b = wal.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(10); BEGIN EXCLUSIVE")
        .unwrap();
    code(&same, "SELECT * FROM t", 5);
    assert_eq!(
        query(&a, "PRAGMA journal_mode=DELETE"),
        vec![vec![json!("delete")]]
    );
    assert!(matches!(
        a.execute("PRAGMA journal_mode=WAL"),
        Err(turso_core::LimboError::InvalidArgument(_))
    ));
    assert!(!a.get_auto_commit());
    code(&same, "SELECT * FROM t", 5);
    for (sql, expected) in [
        ("PRAGMA journal_mode=PERSIST", "persist"),
        ("PRAGMA journal_mode=TRUNCATE", "truncate"),
        ("PRAGMA journal_mode=DELETE", "delete"),
    ] {
        assert_eq!(query(&a, sql), vec![vec![json!(expected)]]);
        assert!(!a.get_auto_commit());
        code(&same, "SELECT * FROM t", 5);
    }
    assert_eq!(query(&b, "PRAGMA journal_mode"), vec![vec![json!("wal")]]);
    b.execute("CREATE TABLE t(v); INSERT INTO t VALUES(20)")
        .unwrap();
    a.execute("ROLLBACK").unwrap();
    assert_eq!(query(&same, "SELECT v FROM t"), vec![vec![json!(10)]]);
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(20)]]);
}

#[test]
fn sql_rollback_reset_and_drop_during_busy_handler_wait_release_pending_exclusion() {
    for reset in [false, true] {
        let (_db, a, b, c) = setup();
        b.execute("BEGIN; SELECT * FROM t").unwrap();
        a.set_busy_handler(Some(Box::new(|_| 1)));
        let mut writer = a
            .prepare("INSERT INTO t VALUES(3,30) RETURNING id")
            .unwrap();
        assert!(matches!(writer.step().unwrap(), StepResult::Row));
        assert!(matches!(writer.step().unwrap(), StepResult::Sleep { .. }));
        code(&c, "SELECT * FROM t", 5);
        if reset {
            writer.reset().unwrap();
        }
        drop(writer);
        assert!(a.get_auto_commit());
        assert!(!a.is_in_write_tx());
        assert_eq!(
            query(&c, "SELECT count(*) FROM t WHERE id=3"),
            vec![vec![json!(0)]]
        );
        assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
        b.execute("ROLLBACK").unwrap();
        a.set_busy_handler(None);
        a.execute("INSERT INTO t VALUES(3,30)").unwrap();
        assert_eq!(
            query(&c, "SELECT v FROM t WHERE id=3"),
            vec![vec![json!(30)]]
        );
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_rollback_lost_commit_reply_keeps_original_identity_and_cannot_replay() {
    let (db, a, b, c) = setup();
    a.execute("BEGIN EXCLUSIVE; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    code(&c, "SELECT * FROM t", 5);
    mako_kv::runtime::drop_next_commit_reply();
    assert!(a.execute("COMMIT").is_err());
    let error = a.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(
        query(&c, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    b.execute("BEGIN EXCLUSIVE; UPDATE t SET v=12 WHERE id=1; COMMIT")
        .unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(a.execute("BEGIN EXCLUSIVE").is_err());
    assert!(a.execute("PRAGMA journal_mode").is_err());
    assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
    assert_eq!(
        query(&c, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(12)]]
    );
}
