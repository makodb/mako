//! Rollback at the current logical record limit, with real table/index trees.
//! This checks rejection cleanup; larger SQLite records remain unsupported.
use super::*;

macro_rules! record_rejection {
    ($name:ident, $operation:literal, $begin:literal, $finish:literal) => {
        #[test]
        fn $name() {
            check_record_rejection($operation, $begin, $finish);
        }
    };
}

record_rejection!(insert_autocommit, "insert", "", "");
record_rejection!(insert_begin, "insert", "BEGIN", "COMMIT");
record_rejection!(insert_savepoint, "insert", "SAVEPOINT s", "RELEASE s");
record_rejection!(update_autocommit, "update", "", "");
record_rejection!(update_begin, "update", "BEGIN", "COMMIT");
record_rejection!(update_savepoint, "update", "SAVEPOINT s", "RELEASE s");
record_rejection!(replace_autocommit, "replace", "", "");
record_rejection!(replace_begin, "replace", "BEGIN", "COMMIT");
record_rejection!(replace_savepoint, "replace", "SAVEPOINT s", "RELEASE s");

fn check_record_rejection(operation: &str, begin: &str, finish: &str) {
    let backend = Arc::new(support::Cluster::new_sql());
    for indexed in [false, true] {
        let mut namespace = [83; 16];
        namespace[0] = u8::from(indexed);
        let db = Database::new(backend.clone(), 1, namespace);
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        conn.execute(
            "CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB); INSERT INTO t VALUES(1,X'11')",
        )
        .unwrap();
        if indexed {
            conn.execute("CREATE INDEX by_v ON t(v)").unwrap();
        }
        if !begin.is_empty() {
            conn.execute(begin).unwrap();
        }
        conn.execute("INSERT INTO t VALUES(2,X'22')").unwrap();
        // The record header makes this value exceed the provider's limit.
        let bytes = mako_sql_storage::MAX_RECORD_BYTES;
        let sql = match operation {
            "insert" => format!("INSERT INTO t VALUES(3,zeroblob({bytes}))"),
            "update" => format!("UPDATE t SET v=zeroblob({bytes}) WHERE id=1"),
            "replace" => format!("INSERT OR REPLACE INTO t VALUES(1,zeroblob({bytes}))"),
            _ => unreachable!(),
        };
        let error = conn.execute(&sql).unwrap_err();
        assert_eq!(error.sqlite_result_code(), 18, "{sql}: {error}");
        assert_eq!(conn.get_auto_commit(), begin.is_empty());
        assert_eq!(
            query(&conn, "SELECT id,hex(v) FROM t ORDER BY id"),
            vec![vec![json!(1), json!("11")], vec![json!(2), json!("22")]],
            "{begin}: {sql}: indexed={indexed}"
        );
        if indexed {
            assert_eq!(
                query(&conn, "SELECT id FROM t INDEXED BY by_v WHERE v=X'11'"),
                vec![vec![json!(1)]]
            );
            assert_eq!(
                query(&conn, "SELECT id FROM t INDEXED BY by_v ORDER BY v"),
                vec![vec![json!(1)], vec![json!(2)]]
            );
        }
        conn.execute("INSERT INTO t VALUES(4,X'44')").unwrap();
        if !finish.is_empty() {
            conn.execute(finish).unwrap();
        }
        assert!(conn.get_auto_commit());
        drop(conn);
        let reopened = db.connect().unwrap();
        assert_eq!(
            query(&reopened, "SELECT id,hex(v) FROM t ORDER BY id"),
            vec![
                vec![json!(1), json!("11")],
                vec![json!(2), json!("22")],
                vec![json!(4), json!("44")]
            ]
        );
        if indexed {
            assert_eq!(
                query(&reopened, "SELECT id FROM t INDEXED BY by_v ORDER BY v"),
                vec![vec![json!(1)], vec![json!(2)], vec![json!(4)]]
            );
        }
    }
}
