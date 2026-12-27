use super::*;
#[test]
fn sql_rowid_update_index_moves_preserve_readers_savepoints_and_reopen() {
    for (name, setup, update, key, value, weight) in [
        (
            "move-key",
            "",
            "UPDATE t SET k=2,v='b',w=2 WHERE k=1",
            2,
            "b",
            2,
        ),
        (
            "same-key",
            "",
            "UPDATE t SET v='b',w=2 WHERE k=1",
            1,
            "b",
            2,
        ),
        (
            "before-trigger",
            "CREATE TRIGGER bu BEFORE UPDATE ON t BEGIN SELECT NEW.k; END",
            "UPDATE t SET v='b',w=2 WHERE k=1",
            1,
            "b",
            2,
        ),
        (
            "update-from",
            "",
            "UPDATE t SET v='b',w=2 FROM (SELECT 1 AS id) AS source WHERE t.k=source.id",
            1,
            "b",
            2,
        ),
        (
            "leave-partial",
            "",
            "UPDATE t SET k=2,w=-1 WHERE k=1",
            2,
            "a",
            -1,
        ),
        (
            "enter-partial",
            "UPDATE t SET w=-1",
            "UPDATE t SET k=2,w=2 WHERE k=1",
            2,
            "a",
            2,
        ),
    ] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE,w INTEGER); CREATE INDEX by_w ON t(w) WHERE w>0; INSERT INTO t VALUES(1,'a',1)").unwrap();
        if !setup.is_empty() {
            conn.execute(setup).unwrap();
        }
        let old = db.connect_readonly().unwrap();
        old.execute("BEGIN").unwrap();
        let original = query(&old, "SELECT * FROM t");
        let original_partial = query(&old, "SELECT * FROM t INDEXED BY by_w WHERE w>0");
        let expected = vec![vec![json!(key), json!(value), json!(weight)]];
        conn.execute("BEGIN; SAVEPOINT s").unwrap();
        conn.execute(update).unwrap();
        assert_eq!(
            query(&conn, "SELECT changes()"),
            vec![vec![json!(1)]],
            "{name}"
        );
        assert_eq!(query(&conn, "SELECT * FROM t"), expected, "{name}");
        assert_clean(&conn);
        conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
        assert_eq!(query(&conn, "SELECT * FROM t"), original, "{name}");
        assert_eq!(
            query(&conn, "SELECT * FROM t INDEXED BY by_w WHERE w>0"),
            original_partial,
            "{name}"
        );
        conn.execute(update).unwrap();
        conn.execute("COMMIT").unwrap();
        assert_eq!(query(&old, "SELECT * FROM t"), original, "{name}");
        assert_eq!(
            query(&old, "SELECT * FROM t INDEXED BY by_w WHERE w>0"),
            original_partial,
            "{name}"
        );
        old.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(query(&reopened, "SELECT * FROM t"), expected, "{name}");
        assert_eq!(
            query(
                &reopened,
                "SELECT * FROM t INDEXED BY sqlite_autoindex_t_1 ORDER BY v"
            ),
            expected,
            "{name}"
        );
        let partial = if weight > 0 { expected } else { Vec::new() };
        assert_eq!(
            query(&reopened, "SELECT * FROM t INDEXED BY by_w WHERE w>0"),
            partial,
            "{name}"
        );
        assert_clean(&reopened);
    }
}
