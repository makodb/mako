use super::*;

#[test]
fn sql_recursive_triggers_keep_prepared_policy_readers_and_savepoints() {
    for suffix in ["", " WITHOUT ROWID"] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER){suffix}; CREATE TRIGGER ai AFTER INSERT ON t WHEN NEW.n<3 BEGIN INSERT INTO t VALUES(NEW.k+1,NEW.n+1); END;")).unwrap();
        let mut writer = conn.prepare("INSERT INTO t VALUES(?1,1)").unwrap();
        let mut enable = conn.prepare("PRAGMA recursive_triggers=ON").unwrap();
        writer
            .bind_at(
                std::num::NonZero::new(1).unwrap(),
                mako_sql::Value::from_i64(1),
            )
            .unwrap();
        writer.run_ignore_rows().unwrap();
        writer.reset().unwrap();
        assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
        enable.run_ignore_rows().unwrap();
        let old = db.connect_readonly().unwrap();
        old.execute("BEGIN").unwrap();
        let original = query(&old, "SELECT * FROM t ORDER BY k");
        conn.execute("BEGIN; SAVEPOINT s").unwrap();
        writer
            .bind_at(
                std::num::NonZero::new(1).unwrap(),
                mako_sql::Value::from_i64(10),
            )
            .unwrap();
        writer.run_ignore_rows().unwrap();
        writer.reset().unwrap();
        assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(5)]]);
        conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
        assert_eq!(query(&conn, "SELECT * FROM t ORDER BY k"), original);
        writer.run_ignore_rows().unwrap();
        writer.reset().unwrap();
        conn.execute("COMMIT").unwrap();
        assert_eq!(query(&old, "SELECT * FROM t ORDER BY k"), original);
        old.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(
            query(&reopened, "SELECT count(*) FROM t"),
            vec![vec![json!(5)]]
        );
        assert_eq!(
            query(&reopened, "PRAGMA recursive_triggers"),
            vec![vec![json!(0)]]
        );
        assert_clean(&reopened);
    }
}

#[test]
fn sql_recursive_depth_failure_keeps_prior_work_and_allows_reuse() {
    for suffix in ["", " WITHOUT ROWID"] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA recursive_triggers=ON; CREATE TABLE t(k INTEGER PRIMARY KEY){suffix}; CREATE TABLE kept(k INTEGER); INSERT INTO t VALUES(-1); CREATE TRIGGER ai AFTER INSERT ON t BEGIN INSERT INTO t VALUES(NEW.k+1); END; BEGIN; INSERT INTO kept VALUES(7);")).unwrap();
        let mut writer = conn.prepare("INSERT INTO t VALUES(1)").unwrap();
        let error = writer.run_ignore_rows().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("too many levels of trigger recursion"),
            "{error}"
        );
        assert!(!conn.get_auto_commit());
        assert_eq!(query(&conn, "SELECT * FROM t"), vec![vec![json!(-1)]]);
        assert_eq!(query(&conn, "SELECT * FROM kept"), vec![vec![json!(7)]]);
        writer.reset().unwrap();
        conn.execute("PRAGMA recursive_triggers=OFF").unwrap();
        writer.run_ignore_rows().unwrap();
        writer.reset().unwrap();
        conn.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(
            query(&reopened, "SELECT * FROM t ORDER BY k"),
            vec![vec![json!(-1)], vec![json!(1)], vec![json!(2)]]
        );
        assert_clean(&reopened);
    }
}

#[test]
fn sql_recursive_replace_pin_errors_restore_indexes_and_release_cursors() {
    for (suffix, update) in [
        ("", "v='b'"),
        (" WITHOUT ROWID", "v='b'"),
        (" WITHOUT ROWID", "k=2,v='new'"),
    ] {
        for timing in ["BEFORE", "AFTER"] {
            let db = database();
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA recursive_triggers=ON; CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE,w INTEGER){suffix}; CREATE TABLE audit(k INTEGER); CREATE TABLE kept(k INTEGER); INSERT INTO t VALUES(1,'a',10),(2,'b',20),(99,'z',0); CREATE TRIGGER td {timing} DELETE ON t WHEN OLD.k=2 BEGIN INSERT INTO audit VALUES(OLD.k); UPDATE OR IGNORE t SET w=w+1 WHERE k=99; END;")).unwrap();
            let old = db.connect_readonly().unwrap();
            old.execute("BEGIN").unwrap();
            let original = query(&old, "SELECT * FROM t ORDER BY v");
            conn.execute("BEGIN; INSERT INTO kept VALUES(7)").unwrap();
            let mut writer = conn
                .prepare(format!("UPDATE OR REPLACE t SET {update} WHERE k=1"))
                .unwrap();
            let error = writer.run_ignore_rows().unwrap_err();
            assert_eq!(error.sqlite_extended_result_code(), 2835, "{error}");
            assert_eq!(query(&conn, "SELECT * FROM t ORDER BY v"), original);
            assert!(query(&conn, "SELECT * FROM audit").is_empty());
            assert_eq!(query(&conn, "SELECT * FROM kept"), vec![vec![json!(7)]]);
            conn.execute("UPDATE t SET w=1 WHERE k=99; UPDATE t SET w=0 WHERE k=99")
                .unwrap();
            writer.reset().unwrap();
            conn.execute("PRAGMA recursive_triggers=OFF").unwrap();
            writer.run_ignore_rows().unwrap();
            writer.reset().unwrap();
            conn.execute("COMMIT").unwrap();
            assert_eq!(query(&old, "SELECT * FROM t ORDER BY v"), original);
            old.execute("COMMIT").unwrap();
            let reopened = db.connect().unwrap();
            assert_eq!(
                query(&reopened, "SELECT count(*) FROM t"),
                vec![vec![json!(2)]]
            );
            assert_clean(&reopened);
        }
    }
}

#[test]
fn sql_recursive_replace_keeps_old_images_after_before_trigger_moves_index() {
    for suffix in ["", " WITHOUT ROWID"] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA recursive_triggers=ON; CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE,w INTEGER){suffix}; CREATE TABLE audit(event TEXT,k INTEGER,w INTEGER); INSERT INTO t VALUES(1,'a',10),(2,'b',20); CREATE TRIGGER tb BEFORE DELETE ON t WHEN OLD.k=2 BEGIN UPDATE t SET v='moved',w=99 WHERE k=OLD.k; INSERT INTO audit VALUES('before',OLD.k,OLD.w); END; CREATE TRIGGER ta AFTER DELETE ON t BEGIN INSERT INTO audit VALUES('after',OLD.k,OLD.w); END; BEGIN; SAVEPOINT s; REPLACE INTO t VALUES(3,'b',30);")).unwrap();
        let replaced = query(&conn, "SELECT * FROM t ORDER BY k");
        assert_eq!(
            replaced,
            vec![
                vec![json!(1), json!("a"), json!(10)],
                vec![json!(3), json!("b"), json!(30)]
            ]
        );
        let audit = vec![
            vec![json!("before"), json!(2), json!(20)],
            vec![json!("after"), json!(2), json!(20)],
        ];
        assert_eq!(query(&conn, "SELECT * FROM audit ORDER BY rowid"), audit);
        conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
        assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
        assert!(query(&conn, "SELECT * FROM audit").is_empty());
        conn.execute("REPLACE INTO t VALUES(3,'b',30); COMMIT")
            .unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(query(&reopened, "SELECT * FROM t ORDER BY k"), replaced);
        assert_eq!(
            query(&reopened, "SELECT * FROM audit ORDER BY rowid"),
            audit
        );
        assert_clean(&reopened);
    }
}
