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
    mode(&a, "PRAGMA main.journal_mode('mEmOrY')", "memory");
    a.execute("SAVEPOINT memory; SELECT * FROM t; ROLLBACK TO memory; RELEASE memory")
        .unwrap();
    mode(&a, "PRAGMA journal_mode", "memory");
    mode(&b, "PRAGMA journal_mode", "delete");
    mode(&db.connect().unwrap(), "PRAGMA journal_mode", "delete");
}

#[test]
fn sql_rollback_variant_changes_depend_on_actual_modification_not_write_admission() {
    let (_db, a, _b, _c) = setup(JournalPolicy::Rollback);
    for requested in ["persist", "truncate", "memory"] {
        for (begin, modified) in [
            ("BEGIN IMMEDIATE", false),
            ("BEGIN; UPDATE t SET v=11 WHERE id=99", false),
            ("BEGIN; UPDATE t SET v=10 WHERE id=1", false),
            ("BEGIN; UPDATE t SET v=11 WHERE id=1", true),
            (
                "BEGIN; SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; ROLLBACK TO s; RELEASE s",
                true,
            ),
            ("SAVEPOINT s; SELECT * FROM t", false),
            ("BEGIN; PRAGMA user_version=0", true),
            (
                "BEGIN; CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY,v)",
                false,
            ),
        ] {
            mode(&a, "PRAGMA journal_mode=DELETE", "delete");
            a.execute(begin).unwrap();
            let expected = if modified { "delete" } else { requested };
            mode(&a, &format!("PRAGMA journal_mode={requested}"), expected);
            a.execute("ROLLBACK").unwrap();
            mode(&a, "PRAGMA journal_mode", expected);
            assert_eq!(
                query(&a, "SELECT v FROM t WHERE id=1"),
                vec![vec![json!(10)]]
            );
        }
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
    mode(&a, "PRAGMA journal_mode=MEMORY", "memory");
    busy(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK TO original; COMMIT").unwrap();
    mode(&a, "PRAGMA journal_mode", "memory");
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

#[test]
fn sql_memory_mode_preserves_statement_savepoint_schema_and_transaction_undo() {
    let (db, a, b, _c) = setup(JournalPolicy::Rollback);
    mode(&a, "PRAGMA journal_mode=MEMORY", "memory");
    a.execute("CREATE UNIQUE INDEX unique_v ON t(v)").unwrap();
    a.execute("BEGIN; INSERT INTO t VALUES(3,30); SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; CREATE TABLE transient(v)").unwrap();
    assert_eq!(
        a.execute("INSERT INTO t VALUES(4,40),(5,30)")
            .unwrap_err()
            .sqlite_result_code(),
        19
    );
    assert!(!a.get_auto_commit());
    assert_eq!(
        query(&a, "SELECT id,v FROM t ORDER BY id"),
        vec![
            vec![json!(1), json!(11)],
            vec![json!(2), json!(20)],
            vec![json!(3), json!(30)]
        ]
    );
    mode(&a, "PRAGMA journal_mode=DELETE", "memory");
    a.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(
            &a,
            "SELECT count(*) FROM sqlite_schema WHERE name='transient'"
        ),
        vec![vec![json!(0)]]
    );
    mode(&a, "PRAGMA journal_mode=PERSIST", "memory");
    a.execute("COMMIT").unwrap();
    a.execute("BEGIN; UPDATE t SET v=99 WHERE id=1; ROLLBACK")
        .unwrap();
    mode(&a, "PRAGMA journal_mode", "memory");
    assert_eq!(
        query(&b, "SELECT id,v FROM t ORDER BY id"),
        vec![
            vec![json!(1), json!(10)],
            vec![json!(2), json!(20)],
            vec![json!(3), json!(30)]
        ]
    );
    let reopened = db.connect().unwrap();
    mode(&reopened, "PRAGMA journal_mode", "delete");
    assert_eq!(
        query(&reopened, "SELECT id FROM t INDEXED BY unique_v WHERE v=30"),
        vec![vec![json!(3)]]
    );
}

#[test]
fn sql_memory_mode_retains_reserved_and_pending_ownership_across_commit_busy() {
    let (db, a, b, c) = setup(JournalPolicy::Rollback);
    mode(&a, "PRAGMA journal_mode=MEMORY", "memory");
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    a.execute("BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1")
        .unwrap();
    busy(&c, "BEGIN IMMEDIATE", 5);
    busy(&a, "COMMIT", 5);
    assert!(!a.get_auto_commit());
    assert!(a.is_in_write_tx());
    mode(&a, "PRAGMA journal_mode", "memory");
    busy(&c, "SELECT * FROM t", 5);
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(10)]]
    );
    b.execute("ROLLBACK").unwrap();
    a.execute("COMMIT").unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    a.execute("BEGIN EXCLUSIVE").unwrap();
    busy(&c, "SELECT * FROM t", 5);
    a.execute("ROLLBACK").unwrap();
    mode(&db.connect().unwrap(), "PRAGMA journal_mode", "delete");
    mode(&b, "PRAGMA journal_mode", "delete");
    mode(&a, "PRAGMA journal_mode", "memory");
}
