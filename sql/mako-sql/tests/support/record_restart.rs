use super::*;

#[test]
fn wal() {
    restart("wal");
}

#[test]
fn rollback() {
    restart("delete");
}

fn restart(policy: &str) {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend.clone(), 1, [99; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute(format!("PRAGMA journal_mode={policy}"))
        .unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB); INSERT INTO t VALUES(1,zeroblob(1720000)); CREATE INDEX by_v ON t(v); BEGIN; SAVEPOINT s; UPDATE t SET v=zeroblob(2000000); ROLLBACK TO s; RELEASE s; INSERT INTO t VALUES(2,zeroblob(860000)); COMMIT").unwrap();
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
    drop(conn);
    drop(db);
    let backend =
        Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL connection retained backend"));
    let backend = Arc::new(backend.reopen());
    let db = Database::new(backend, 1, [99; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t ORDER BY id"),
        [vec![1, 1720000], vec![2, 860000]]
    );
    assert_eq!(
        integers(
            &conn,
            "SELECT id FROM t INDEXED BY by_v WHERE v=zeroblob(1720000)"
        ),
        [vec![1]]
    );
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
}
