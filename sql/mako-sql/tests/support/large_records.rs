use super::{integers, record_database};
use mako_sql::{Connection, Value};

fn integrity(conn: &Connection) {
    let mut results = Vec::new();
    conn.prepare("PRAGMA integrity_check")
        .unwrap()
        .run_with_row_callback(|row| {
            for value in row.get_values() {
                match value {
                    Value::Text(text) => results.push(text.as_str()?.to_owned()),
                    other => panic!("unexpected integrity result: {other:?}"),
                }
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(results, ["ok"]);
}

#[test]
fn large_table_and_index_records_survive_rollback_and_reconnect() {
    let db = record_database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, v BLOB); INSERT INTO t VALUES(1,zeroblob(1720000)); CREATE INDEX by_v ON t(v)").unwrap();
    conn.execute("BEGIN; SAVEPOINT s; UPDATE t SET v=zeroblob(2000000); ROLLBACK TO s; RELEASE s; INSERT INTO t VALUES(2,zeroblob(860000)); COMMIT").unwrap();
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t ORDER BY id"),
        [vec![1, 1720000], vec![2, 860000]]
    );
    drop(conn);
    let conn = db.connect().unwrap();
    assert_eq!(
        integers(
            &conn,
            "SELECT id FROM t INDEXED BY by_v WHERE v=zeroblob(1720000)"
        ),
        [vec![1]]
    );
    assert_eq!(
        integers(&conn, "SELECT id FROM t INDEXED BY by_v ORDER BY v"),
        [vec![2], vec![1]]
    );
    integrity(&conn);
    conn.execute("BEGIN; DELETE FROM t WHERE id=1; ROLLBACK")
        .unwrap();
    assert_eq!(
        integers(&conn, "SELECT count(*) FROM t INDEXED BY by_v"),
        [vec![2]]
    );
    conn.execute("DELETE FROM t").unwrap();
    integrity(&conn);
    assert_eq!(integers(&conn, "SELECT count(*) FROM t"), [vec![0]]);
}

#[test]
fn configured_length_limit_preserves_prior_statement_and_index_effects() {
    for operation in [
        "INSERT INTO t VALUES(3,zeroblob(1048576))",
        "UPDATE t SET v=zeroblob(1048576) WHERE id=1",
        "INSERT OR REPLACE INTO t VALUES(1,zeroblob(1048576))",
    ] {
        let db = record_database();
        let conn = db.connect().unwrap();
        conn.set_limit(0, 1024 * 1024);
        conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB); CREATE INDEX by_v ON t(v); INSERT INTO t VALUES(1,X'11'); BEGIN; INSERT INTO t VALUES(2,X'22')").unwrap();
        assert_eq!(
            conn.execute(operation).unwrap_err().sqlite_result_code(),
            18
        );
        assert!(!conn.get_auto_commit());
        assert_eq!(
            integers(&conn, "SELECT id FROM t INDEXED BY by_v ORDER BY v"),
            [vec![1], vec![2]]
        );
        conn.execute("INSERT INTO t VALUES(4,X'44'); COMMIT")
            .unwrap();
        drop(conn);
        let conn = db.connect().unwrap();
        assert_eq!(
            integers(&conn, "SELECT id FROM t INDEXED BY by_v ORDER BY v"),
            [vec![1], vec![2], vec![4]]
        );
    }
}

#[test]
fn transaction_budget_rejects_large_effects_without_publishing_partial_chunks() {
    let db = record_database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB); INSERT INTO t VALUES(1,X'11'); BEGIN; INSERT INTO t VALUES(2,X'22')").unwrap();
    conn.execute("INSERT INTO t VALUES(3,zeroblob(33554432))")
        .unwrap_err();
    assert!(conn
        .last_storage_error()
        .unwrap()
        .to_string()
        .contains("private state budget"));
    assert!(!conn.get_auto_commit());
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t ORDER BY id"),
        [vec![1, 1], vec![2, 1]]
    );
    conn.execute("INSERT INTO t VALUES(4,X'44'); COMMIT")
        .unwrap();
    integrity(&conn);
    drop(conn);
    let conn = db.connect().unwrap();
    assert_eq!(
        integers(&conn, "SELECT id FROM t ORDER BY id"),
        [vec![1], vec![2], vec![4]]
    );
}
