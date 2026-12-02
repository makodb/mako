use super::*;

#[test]
fn sqlite_private_memory_page_controls() {
    attachment_matrix::replay_fixture(
        include_str!("../fixtures/private_page_histories.json"),
        "private-memory-page-controls",
    );
}

#[test]
fn sqlite_private_temporary_page_controls() {
    attachment_matrix::replay_fixture(
        include_str!("../fixtures/private_page_histories.json"),
        "private-temporary-page-controls",
    );
}

#[test]
fn sql_private_cdc_admits_main_and_rolls_back_data_with_its_change_records() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE turso_cdc(change_id INTEGER PRIMARY KEY AUTOINCREMENT, change_time INTEGER, change_type INTEGER, table_name TEXT, id, before BLOB, after BLOB, updates BLOB); PRAGMA capture_data_changes_conn('full'); ATTACH ':memory:' AS aux; CREATE TABLE aux.t1(x INTEGER, y TEXT); INSERT INTO aux.t1 VALUES(1,'hello')").unwrap();
    assert_eq!(query(&conn, "SELECT table_name,change_type FROM turso_cdc WHERE table_name!='sqlite_schema' ORDER BY change_id"), vec![vec![json!("t1"), json!(1)]]);
    conn.execute("BEGIN; SAVEPOINT s; UPDATE aux.t1 SET y='undone'; INSERT INTO aux.t1 VALUES(2,'undone'); ROLLBACK TO s; RELEASE s; UPDATE aux.t1 SET y='new'; COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT x,y FROM aux.t1"),
        vec![vec![json!(1), json!("new")]]
    );
    assert_eq!(
        query(
            &conn,
            "SELECT change_type FROM turso_cdc WHERE table_name='t1' ORDER BY change_id"
        ),
        vec![vec![json!(1)], vec![json!(0)]]
    );
    conn.execute("BEGIN; DELETE FROM aux.t1; ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*) FROM aux.t1"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(
            &conn,
            "SELECT count(*) FROM turso_cdc WHERE table_name='t1'"
        ),
        vec![vec![json!(2)]]
    );
    conn.execute("DELETE FROM aux.t1").unwrap();
    assert_eq!(
        query(
            &db.connect().unwrap(),
            "SELECT change_type FROM turso_cdc WHERE table_name='t1' ORDER BY change_id"
        ),
        vec![vec![json!(1)], vec![json!(0)], vec![json!(-1)]]
    );
}

#[test]
fn sql_private_cdc_refused_main_writer_leaves_the_private_table_unchanged() {
    let (db, _, _) = catalog_handles::fixture(mako_sql::JournalPolicy::Rollback);
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE turso_cdc(change_id INTEGER PRIMARY KEY AUTOINCREMENT, change_time INTEGER, change_type INTEGER, table_name TEXT, id, before BLOB, after BLOB, updates BLOB); ATTACH ':memory:' AS aux; CREATE TABLE aux.t(x); PRAGMA capture_data_changes_conn('full')").unwrap();
    let blocker = db.connect().unwrap();
    blocker.execute("BEGIN IMMEDIATE").unwrap();
    assert_eq!(
        conn.execute("INSERT INTO aux.t VALUES(7)")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    assert_eq!(
        query(&conn, "SELECT count(*) FROM aux.t"),
        vec![vec![json!(0)]]
    );
    blocker.execute("ROLLBACK").unwrap();
    conn.execute("INSERT INTO aux.t VALUES(8)").unwrap();
    assert_eq!(query(&conn, "SELECT x FROM aux.t"), vec![vec![json!(8)]]);
    assert_eq!(
        query(
            &db.connect().unwrap(),
            "SELECT count(*) FROM turso_cdc WHERE table_name='t'"
        ),
        vec![vec![json!(1)]]
    );
}

#[test]
fn sql_private_cdc_lost_commit_fences_the_connection_without_replaying_change_records() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE turso_cdc(change_id INTEGER PRIMARY KEY AUTOINCREMENT, change_time INTEGER, change_type INTEGER, table_name TEXT, id, before BLOB, after BLOB, updates BLOB); ATTACH ':memory:' AS aux; CREATE TABLE aux.t(x); PRAGMA capture_data_changes_conn('full')").unwrap();
    let mut statement = conn.prepare("INSERT INTO aux.t VALUES(7)").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(statement.run_ignore_rows().is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    for sql in [
        "SELECT 1",
        "SELECT * FROM aux.t",
        "INSERT INTO aux.t VALUES(7)",
        "ROLLBACK",
    ] {
        assert!(conn.execute(sql).is_err());
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    drop(statement);
    drop(conn);
    assert_eq!(
        query(
            &db.connect().unwrap(),
            "SELECT count(*) FROM turso_cdc WHERE table_name='t'"
        ),
        vec![vec![json!(1)]]
    );
}
