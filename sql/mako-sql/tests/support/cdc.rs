//! CDC records must finish under the same Mako transaction as the changed rows.
use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn setup(policy: JournalPolicy) -> (Database, Connection) {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(x); PRAGMA capture_data_changes_conn('full')")
        .unwrap();
    (db, conn)
}

fn records(conn: &Connection) -> Vec<Vec<Value>> {
    query(
        conn,
        "SELECT change_type,id FROM turso_cdc ORDER BY change_id",
    )
}

fn assert_one_transaction(conn: &Connection) {
    assert_eq!(
        query(conn, "SELECT count(DISTINCT change_txn_id) FROM turso_cdc"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(conn, "SELECT count(*) FROM turso_cdc WHERE change_type=2"),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_cdc_commit_waits_for_a_sibling_writer_and_does_not_repeat() {
    let (db, conn) = setup(JournalPolicy::Wal);
    conn.execute("BEGIN; INSERT INTO t VALUES(7)").unwrap();
    let mut writer = conn.prepare("INSERT INTO t VALUES(8) RETURNING x").unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    assert_eq!(conn.execute("COMMIT").unwrap_err().sqlite_result_code(), 5);
    assert!(!conn.get_auto_commit());
    writer.run_ignore_rows().unwrap();
    drop(writer);
    conn.execute("COMMIT").unwrap();
    assert!(conn.get_auto_commit());
    let check = db.connect().unwrap();
    assert_eq!(
        query(&check, "SELECT x FROM t ORDER BY x"),
        vec![vec![json!(7)], vec![json!(8)]]
    );
    let expected = vec![
        vec![json!(1), json!(1)],
        vec![json!(1), json!(2)],
        vec![json!(2), Value::Null],
    ];
    assert_eq!(records(&check), expected);
    assert_one_transaction(&check);
    conn.execute("BEGIN; COMMIT; BEGIN; INSERT INTO t VALUES(9); ROLLBACK")
        .unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(records(&reopened), expected);
    assert_eq!(
        query(&reopened, "SELECT x FROM t ORDER BY x"),
        vec![vec![json!(7)], vec![json!(8)]]
    );
}

#[test]
fn sql_cdc_foreign_key_commit_failure_keeps_the_transaction_without_a_record() {
    let (db, conn) = setup(JournalPolicy::Wal);
    conn.execute("PRAGMA capture_data_changes_conn('off'); PRAGMA foreign_keys=ON; CREATE TABLE p(id PRIMARY KEY); CREATE TABLE c(x REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED); PRAGMA capture_data_changes_conn('full'); BEGIN; INSERT INTO c VALUES(1)").unwrap();
    assert_eq!(
        conn.execute("COMMIT")
            .unwrap_err()
            .sqlite_extended_result_code(),
        787
    );
    assert!(!conn.get_auto_commit());
    assert_eq!(records(&conn), vec![vec![json!(1), json!(1)]]);
    conn.execute("INSERT INTO p VALUES(1); COMMIT").unwrap();
    let check = db.connect().unwrap();
    assert_one_transaction(&check);
    assert_eq!(
        query(&check, "SELECT c.x,p.id FROM c JOIN p ON c.x=p.id"),
        vec![vec![json!(1), json!(1)]]
    );
    assert_eq!(
        query(
            &check,
            "SELECT change_type,table_name FROM turso_cdc ORDER BY change_id"
        ),
        vec![
            vec![json!(1), json!("c")],
            vec![json!(1), json!("p")],
            vec![json!(2), Value::Null]
        ]
    );
}

#[test]
fn sql_cdc_empty_and_read_only_commits_do_not_wait_for_a_foreign_writer() {
    for policy in [JournalPolicy::Wal, JournalPolicy::Rollback] {
        let (db, conn) = setup(policy);
        let writer = db.connect().unwrap();
        writer
            .execute("BEGIN IMMEDIATE; INSERT INTO t VALUES(7)")
            .unwrap();
        conn.execute("BEGIN; COMMIT; BEGIN; SELECT * FROM t; COMMIT")
            .unwrap();
        assert!(conn.get_auto_commit());
        assert_eq!(records(&conn), Vec::<Vec<Value>>::new());
        writer.execute("ROLLBACK").unwrap();
        assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    }
}

#[test]
fn sql_cdc_busy_commit_removes_its_record_before_retry() {
    let (db, conn) = setup(JournalPolicy::Rollback);
    let reader = db.connect().unwrap();
    reader.execute("BEGIN; SELECT * FROM t").unwrap();
    conn.execute("BEGIN; INSERT INTO t VALUES(7)").unwrap();
    assert_eq!(conn.execute("COMMIT").unwrap_err().sqlite_result_code(), 5);
    assert!(!conn.get_auto_commit());
    assert_eq!(records(&conn), vec![vec![json!(1), json!(1)]]);
    reader.execute("ROLLBACK").unwrap();
    conn.execute("COMMIT").unwrap();
    let check = db.connect().unwrap();
    assert_eq!(
        records(&check),
        vec![vec![json!(1), json!(1)], vec![json!(2), Value::Null]]
    );
    assert_one_transaction(&check);
    assert_eq!(query(&check, "SELECT x FROM t"), vec![vec![json!(7)]]);
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_cdc_unknown_commit_keeps_one_identity_and_one_record() {
    let (db, conn) = setup(JournalPolicy::Wal);
    conn.execute("BEGIN; INSERT INTO t VALUES(7)").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn
        .last_storage_error()
        .expect("saved CDC completion error");
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    for resolved in [false, true] {
        if resolved {
            assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        }
        for sql in ["COMMIT", "ROLLBACK", "SELECT 1", "INSERT INTO t VALUES(8)"] {
            assert!(conn.execute(sql).is_err(), "unfenced CDC completion: {sql}");
            let error = conn.last_storage_error().unwrap();
            assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
            assert_eq!(error.transaction_id(), Some(id));
        }
    }
    let check = db.connect().unwrap();
    assert_eq!(
        records(&check),
        vec![vec![json!(1), json!(1)], vec![json!(2), Value::Null]]
    );
    assert_one_transaction(&check);
    assert_eq!(query(&check, "SELECT x FROM t"), vec![vec![json!(7)]]);
}
