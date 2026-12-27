//! Recovery maintenance through logical SQL catalogs keeps transaction ownership.
use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn checkpoint(conn: &Connection, sql: &str) {
    assert_eq!(query(conn, sql), vec![vec![json!(0), json!(-1), json!(-1)]]);
}

#[test]
fn idle_modes() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(1,11)")
        .unwrap();
    for sql in [
        "PRAGMA wal_checkpoint",
        "PRAGMA wal_checkpoint(FULL)",
        "PRAGMA wal_checkpoint(RESTART)",
        "PRAGMA wal_checkpoint(TRUNCATE)",
    ] {
        checkpoint(&conn, sql);
        assert!(conn.get_auto_commit());
        assert_eq!(
            query(&conn, "SELECT k FROM t WHERE v=11"),
            vec![vec![json!(1)]]
        );
    }
    assert_clean(&conn);
}

fn restart_with_readers_and_private_writes(policy: JournalPolicy) {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let writer = db.connect().unwrap();
    writer
        .execute(
            "CREATE TABLE t(k INTEGER PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(1,10),(2,20)",
        )
        .unwrap();
    let reader_conn = db.connect().unwrap();
    let mut reader = reader_conn.prepare("SELECT k,v FROM t ORDER BY k").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    writer.execute("BEGIN; INSERT INTO t VALUES(3,30)").unwrap();
    let maintenance = db.connect().unwrap();
    checkpoint(&maintenance, "PRAGMA wal_checkpoint(FULL)");
    assert!(!writer.get_auto_commit());
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 2);
    assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), 20);
    assert!(matches!(reader.step().unwrap(), StepResult::Done));
    drop(reader);
    assert_eq!(
        query(&maintenance, "SELECT count(*) FROM t"),
        vec![vec![json!(2)]]
    );
    writer
        .execute("ROLLBACK; INSERT INTO t VALUES(4,40)")
        .unwrap();
    checkpoint(&maintenance, "PRAGMA wal_checkpoint(TRUNCATE)");
    drop(maintenance);
    drop(reader_conn);
    drop(writer);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("closed checkpoint handles retained the runtime"),
    };
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(&conn, "SELECT k,v FROM t ORDER BY k"),
        vec![
            vec![json!(1), json!(10)],
            vec![json!(2), json!(20)],
            vec![json!(4), json!(40)]
        ]
    );
    assert_eq!(
        query(&conn, "SELECT k FROM t WHERE v=40"),
        vec![vec![json!(4)]]
    );
    assert_clean(&conn);
}

#[test]
fn wal_restart() {
    restart_with_readers_and_private_writes(JournalPolicy::Wal);
}

#[test]
fn rollback_restart() {
    restart_with_readers_and_private_writes(JournalPolicy::Rollback);
}

#[test]
fn unknown_commit_keeps_original_identity() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(k INTEGER PRIMARY KEY,v UNIQUE); BEGIN; INSERT INTO t VALUES(1,11)",
    )
    .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert!(conn.execute("PRAGMA wal_checkpoint").is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    let maintenance = db.connect().unwrap();
    checkpoint(&maintenance, "PRAGMA wal_checkpoint(FULL)");
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.execute("PRAGMA wal_checkpoint").is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(
        query(&maintenance, "SELECT k FROM t WHERE v=11"),
        vec![vec![json!(1)]]
    );
    assert_clean(&maintenance);
}

#[test]
fn selected_catalog_transaction() {
    let cluster = Arc::new(support::Cluster::new_sql_tables());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    let aux = Database::new(cluster, 2, [8; 16]);
    db.initialize().unwrap();
    aux.initialize().unwrap();
    let db = db.with_catalog("checkpoint_aux", &aux).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("ATTACH 'checkpoint_aux' AS aux; CREATE TABLE main.t(v); CREATE TABLE aux.t(v); INSERT INTO main.t VALUES(1); INSERT INTO aux.t VALUES(2)").unwrap();
    conn.execute("BEGIN; SELECT * FROM aux.t").unwrap();
    checkpoint(&conn, "PRAGMA main.wal_checkpoint");
    assert!(!conn.get_auto_commit());
    assert_eq!(
        conn.execute("PRAGMA aux.wal_checkpoint")
            .unwrap_err()
            .sqlite_result_code(),
        6
    );
    conn.execute("ROLLBACK; BEGIN; INSERT INTO main.t VALUES(3)")
        .unwrap();
    checkpoint(&conn, "PRAGMA aux.wal_checkpoint");
    assert!(!conn.get_auto_commit());
    assert_eq!(
        conn.execute("PRAGMA main.wal_checkpoint")
            .unwrap_err()
            .sqlite_result_code(),
        6
    );
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(1)]]);
    assert_eq!(query(&conn, "SELECT * FROM aux.t"), vec![vec![json!(2)]]);
    assert_clean(&conn);
}
