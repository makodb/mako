use super::*;
use turso_core::{LimboError, StepResult};

#[test]
fn sql_reports_its_wal_policy_without_changing_transaction_state() {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
        .unwrap();
    let b = db.connect().unwrap();
    for begin in [None, Some("BEGIN"), Some("BEGIN IMMEDIATE")] {
        if let Some(begin) = begin {
            a.execute(begin).unwrap();
            a.execute("SELECT * FROM t").unwrap();
        }
        let state = a.get_tx_state();
        for sql in [
            "PRAGMA journal_mode",
            "PRAGMA main.journal_mode",
            "PRAGMA journal_mode=WAL",
            "PRAGMA main.journal_mode('wAl')",
            "PRAGMA journal_mode=unrecognized_mode",
        ] {
            assert_eq!(query(&a, sql), vec![vec![json!("wal")]], "{sql}");
            assert_eq!(a.get_auto_commit(), begin.is_none(), "{sql}");
            assert_eq!(a.get_tx_state(), state, "{sql}");
        }
        if begin.is_some() {
            a.execute("ROLLBACK").unwrap();
        }
    }
    assert_eq!(query(&b, "PRAGMA journal_mode"), vec![vec![json!("wal")]]);
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(10)]]);
}

#[test]
fn sql_native_journal_controls_fail_before_changing_a_reserved_transaction() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); BEGIN IMMEDIATE; INSERT INTO t VALUES(11)")
        .unwrap();
    for sql in [
        "PRAGMA locking_mode",
        "PRAGMA locking_mode=EXCLUSIVE",
        "PRAGMA wal_autocheckpoint",
        "PRAGMA wal_autocheckpoint=1",
        "PRAGMA synchronous",
        "PRAGMA synchronous=OFF",
        "PRAGMA journal_mode=DELETE",
        "PRAGMA journal_mode=TRUNCATE",
        "PRAGMA journal_mode=PERSIST",
        "PRAGMA journal_mode=OFF",
        "PRAGMA journal_mode=MEMORY",
        "PRAGMA journal_mode=MVCC",
        "PRAGMA journal_mode=experimental_mvcc",
        "PRAGMA wal_checkpoint",
    ] {
        assert!(
            matches!(a.execute(sql), Err(LimboError::InvalidArgument(_))),
            "{sql}"
        );
        assert!(!a.get_auto_commit());
        assert_eq!(
            b.execute("BEGIN IMMEDIATE")
                .unwrap_err()
                .sqlite_result_code(),
            5
        );
    }
    a.execute("COMMIT").unwrap();
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(11)]]);
    b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn sql_wal_exclusive_keeps_old_readers_and_refuses_stale_writer_upgrade() {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let b = db.connect().unwrap();
    let c = db.connect().unwrap();
    let mut reader = b.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("BEGIN EXCLUSIVE; SAVEPOINT s; UPDATE t SET v=99; ROLLBACK TO s; RELEASE s")
        .unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(20)]]
    );
    assert_eq!(
        c.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    assert_eq!(
        b.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    a.execute("UPDATE t SET v=21 WHERE id=2; COMMIT").unwrap();
    assert_eq!(
        b.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_extended_result_code(),
        517
    );
    assert!(b.get_auto_commit());
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(reader);
    b.execute("BEGIN EXCLUSIVE; COMMIT").unwrap();
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=2"),
        vec![vec![json!(21)]]
    );
}
