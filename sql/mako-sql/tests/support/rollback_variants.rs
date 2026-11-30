use super::*;
use mako_sql::JournalPolicy;
use turso_core::StepResult;

fn setup(policy: JournalPolicy) -> (Database, Connection, Connection, Connection) {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let b = db.connect().unwrap();
    let c = db.connect().unwrap();
    (db, a, b, c)
}
fn mode(conn: &Connection, sql: &str, expected: &str) {
    let state = conn.get_tx_state();
    let autocommit = conn.get_auto_commit();
    assert_eq!(query(conn, sql), vec![vec![json!(expected)]], "{sql}");
    assert_eq!(conn.get_tx_state(), state, "{sql}");
    assert_eq!(conn.get_auto_commit(), autocommit, "{sql}");
}
fn busy(conn: &Connection, sql: &str, expected: i32) {
    assert_eq!(
        conn.execute(sql).unwrap_err().sqlite_extended_result_code(),
        expected,
        "{sql}"
    );
}

#[test]
fn sql_wal_identical_row_updates_keep_foreign_snapshot_upgrade_valid() {
    let (_db, a, b, _c) = setup(JournalPolicy::Wal);
    for (sql, changes, publishes) in [
        ("UPDATE t SET v=10 WHERE id=1", Some(1), false),
        ("UPDATE t SET v=11 WHERE id=99", Some(0), false),
        ("UPDATE t SET v=11 WHERE id=1", Some(1), true),
        ("PRAGMA user_version=0", None, true),
    ] {
        a.execute("UPDATE t SET v=10 WHERE id=1").unwrap();
        let mut reader = b.prepare("SELECT v FROM t ORDER BY id").unwrap();
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        a.execute(sql).unwrap();
        if let Some(changes) = changes {
            assert_eq!(query(&a, "SELECT changes()"), vec![vec![json!(changes)]]);
        }
        if publishes {
            busy(&b, "BEGIN IMMEDIATE", 517);
            assert!(b.get_auto_commit());
        } else {
            b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
        }
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
        drop(reader);
        b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    }
}

#[test]
fn sql_rollback_variants_are_connection_local_and_survive_transaction_undo() {
    let (db, a, b, _c) = setup(JournalPolicy::Rollback);
    mode(&a, "PRAGMA journal_mode=pErSiSt", "persist");
    mode(&b, "PRAGMA journal_mode", "delete");
    a.execute("SAVEPOINT outer; SELECT * FROM t").unwrap();
    mode(&a, "PRAGMA journal_mode=TRUNCATE", "truncate");
    a.execute("ROLLBACK TO outer; RELEASE outer").unwrap();
    mode(&a, "PRAGMA journal_mode", "truncate");
    a.execute("BEGIN IMMEDIATE").unwrap();
    mode(&a, "PRAGMA journal_mode=PERSIST", "persist");
    a.execute("ROLLBACK").unwrap();
    mode(&a, "PRAGMA journal_mode=unrecognized_mode", "persist");
    mode(&db.connect().unwrap(), "PRAGMA journal_mode", "delete");
    mode(&b, "PRAGMA journal_mode", "delete");
}

#[test]
fn sql_rollback_variant_changes_depend_on_actual_modification_not_write_admission() {
    let (_db, a, _b, _c) = setup(JournalPolicy::Rollback);
    for (begin, expected) in [
        ("BEGIN IMMEDIATE", "persist"),
        ("BEGIN; UPDATE t SET v=11 WHERE id=99", "persist"),
        ("BEGIN; UPDATE t SET v=10 WHERE id=1", "persist"),
        ("BEGIN; UPDATE t SET v=11 WHERE id=1", "delete"),
        (
            "BEGIN; SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; ROLLBACK TO s; RELEASE s",
            "delete",
        ),
        ("SAVEPOINT s; SELECT * FROM t", "persist"),
        ("BEGIN; PRAGMA user_version=0", "delete"),
        (
            "BEGIN; CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY,v)",
            "persist",
        ),
    ] {
        mode(&a, "PRAGMA journal_mode=DELETE", "delete");
        a.execute(begin).unwrap();
        mode(&a, "PRAGMA journal_mode=PERSIST", expected);
        a.execute("ROLLBACK").unwrap();
        mode(&a, "PRAGMA journal_mode", expected);
        assert_eq!(
            query(&a, "SELECT v FROM t WHERE id=1"),
            vec![vec![json!(10)]]
        );
    }
}

#[test]
fn sql_rollback_variant_changes_keep_pending_exclusion_and_the_original_reader() {
    let (_db, a, b, c) = setup(JournalPolicy::Rollback);
    a.execute("BEGIN; SAVEPOINT original").unwrap();
    let mut reader = a.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    busy(&a, "BEGIN EXCLUSIVE", 5);
    mode(&a, "PRAGMA journal_mode=PERSIST", "persist");
    busy(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK TO original; COMMIT").unwrap();
    mode(&a, "PRAGMA journal_mode", "persist");
    busy(&c, "SELECT * FROM t", 5);
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(reader);
    assert_eq!(query(&c, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
    b.execute("ROLLBACK").unwrap();
}

#[test]
fn sql_modified_transactions_ignore_recognized_journal_requests_without_switching_policy() {
    for (policy, expected) in [
        (JournalPolicy::Wal, "wal"),
        (JournalPolicy::Rollback, "delete"),
    ] {
        let (_db, a, b, _c) = setup(policy);
        a.execute("BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1")
            .unwrap();
        for sql in [
            "PRAGMA journal_mode=DELETE",
            "PRAGMA journal_mode=PERSIST",
            "PRAGMA journal_mode=TRUNCATE",
            "PRAGMA journal_mode=WAL",
            "PRAGMA journal_mode=MEMORY",
            "PRAGMA journal_mode=OFF",
        ] {
            mode(&a, sql, expected);
            busy(&b, "BEGIN IMMEDIATE", 5);
        }
        a.execute("ROLLBACK").unwrap();
        mode(&a, "PRAGMA journal_mode", expected);
        assert_eq!(
            query(&b, "SELECT v FROM t WHERE id=1"),
            vec![vec![json!(10)]]
        );
    }
}
