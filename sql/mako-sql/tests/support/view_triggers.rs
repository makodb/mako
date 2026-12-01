use super::*;

#[test]
fn sql_view_triggers_keep_readers_and_failed_statement_undo() {
    for suffix in ["", " WITHOUT ROWID"] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE){suffix}; CREATE VIEW v AS SELECT k,v FROM t; CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN INSERT INTO t VALUES(NEW.k,NEW.v); END; CREATE TRIGGER vd INSTEAD OF DELETE ON v BEGIN DELETE FROM t WHERE k=OLD.k; END; INSERT INTO v VALUES(1,'a'),(2,'b');")).unwrap();
        let old = db.connect_readonly().unwrap();
        old.execute("BEGIN").unwrap();
        let original = query(&old, "SELECT * FROM v ORDER BY k");
        conn.execute("BEGIN; SAVEPOINT s").unwrap();
        assert_eq!(
            query(&conn, "DELETE FROM v WHERE k=1 RETURNING k,v"),
            vec![vec![json!(1), json!("a")]]
        );
        assert_eq!(query(&conn, "SELECT changes()"), vec![vec![json!(0)]]);
        let error = conn
            .execute("INSERT INTO v VALUES(3,'c'),(4,'b')")
            .unwrap_err();
        assert_eq!(error.sqlite_extended_result_code(), 2067);
        assert!(!conn.get_auto_commit());
        assert_eq!(
            query(&conn, "SELECT * FROM t ORDER BY k"),
            vec![vec![json!(2), json!("b")]]
        );
        assert_eq!(query(&old, "SELECT * FROM v ORDER BY k"), original);
        conn.execute("ROLLBACK TO s; RELEASE s; DELETE FROM v WHERE k=2; INSERT INTO v VALUES(3,'c'); COMMIT").unwrap();
        assert_eq!(query(&old, "SELECT * FROM v ORDER BY k"), original);
        old.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(
            query(&reopened, "SELECT * FROM v ORDER BY k"),
            vec![vec![json!(1), json!("a")], vec![json!(3), json!("c")]]
        );
        assert_clean(&reopened);
    }
}

#[test]
fn sql_view_update_from_keeps_duplicate_images_and_savepoints() {
    for suffix in ["", " WITHOUT ROWID"] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER){suffix}; CREATE INDEX by_n ON t(n); INSERT INTO t VALUES(1,10),(2,20); CREATE TABLE audit(k,oldn,newn); CREATE VIEW v AS SELECT k,n FROM t; CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN INSERT INTO audit VALUES(OLD.k,OLD.n,NEW.n); UPDATE t SET n=NEW.n WHERE k=OLD.k; END;")).unwrap();
        let old = db.connect_readonly().unwrap();
        old.execute("BEGIN").unwrap();
        let original = query(&old, "SELECT * FROM v ORDER BY k");
        let statement="UPDATE v SET n=src.n FROM (SELECT 1 k,100 n UNION ALL SELECT 1,100 UNION ALL SELECT 2,300) src WHERE v.k=src.k";
        conn.execute("BEGIN; SAVEPOINT s").unwrap();
        conn.execute(statement).unwrap();
        assert_eq!(query(&conn, "SELECT changes()"), vec![vec![json!(0)]]);
        assert_eq!(
            query(&conn, "SELECT * FROM audit ORDER BY k,newn"),
            vec![
                vec![json!(1), json!(10), json!(100)],
                vec![json!(1), json!(10), json!(100)],
                vec![json!(2), json!(20), json!(300)]
            ]
        );
        assert_eq!(
            query(&conn, "SELECT k,n FROM t INDEXED BY by_n ORDER BY n"),
            vec![vec![json!(1), json!(100)], vec![json!(2), json!(300)]]
        );
        conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
        assert_eq!(query(&conn, "SELECT * FROM v ORDER BY k"), original);
        assert!(query(&conn, "SELECT * FROM audit").is_empty());
        conn.execute(statement).unwrap();
        conn.execute("COMMIT").unwrap();
        assert_eq!(query(&old, "SELECT * FROM v ORDER BY k"), original);
        old.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(
            query(&reopened, "SELECT n FROM v ORDER BY k"),
            vec![vec![json!(100)], vec![json!(300)]]
        );
        assert_clean(&reopened);
    }
}

#[test]
fn sql_view_trigger_schema_rollback_reprepares_cached_writes() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER); INSERT INTO t VALUES(1,10); CREATE VIEW v AS SELECT k,n FROM t; CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN UPDATE t SET n=NEW.n WHERE k=OLD.k; END;").unwrap();
    let mut writer = conn.prepare("UPDATE v SET n=n+1").unwrap();
    let catalog = query(
        &conn,
        "SELECT type,name,sql FROM sqlite_schema ORDER BY name",
    );
    conn.execute("BEGIN; SAVEPOINT s").unwrap();
    let error = conn
        .execute("ALTER TABLE t RENAME COLUMN n TO number")
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("error in trigger vu after rename"),
        "{error}"
    );
    assert_eq!(
        query(
            &conn,
            "SELECT type,name,sql FROM sqlite_schema ORDER BY name"
        ),
        catalog
    );
    writer.run_ignore_rows().unwrap();
    writer.reset().unwrap();
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT; BEGIN; DROP VIEW v; ROLLBACK")
        .unwrap();
    writer.run_ignore_rows().unwrap();
    writer.reset().unwrap();
    assert_eq!(query(&conn, "SELECT n FROM v"), vec![vec![json!(11)]]);
    let other = db.connect().unwrap();
    other.execute("DROP VIEW v; CREATE VIEW v AS SELECT k,n AS n FROM t; CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN UPDATE t SET n=NEW.n WHERE k=OLD.k; END; ALTER TABLE t RENAME COLUMN n TO number").unwrap();
    writer.run_ignore_rows().unwrap();
    writer.reset().unwrap();
    assert_eq!(query(&conn, "SELECT number FROM t"), vec![vec![json!(12)]]);
    other.execute("DROP VIEW v").unwrap();
    assert!(writer.run_ignore_rows().is_err());
    writer.reset().unwrap();
    assert!(query(&conn, "SELECT name FROM sqlite_schema WHERE type='trigger'").is_empty());
    assert_clean(&conn);
}

#[test]
fn sql_view_triggers_and_indexes_survive_engine_restart() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE) WITHOUT ROWID; CREATE VIEW v AS SELECT k,v FROM t; CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN INSERT INTO t VALUES(NEW.k,NEW.v); END; CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN UPDATE t SET k=NEW.k,v=NEW.v WHERE k=OLD.k; END; CREATE TRIGGER vd INSTEAD OF DELETE ON v BEGIN DELETE FROM t WHERE k=OLD.k; END; INSERT INTO v VALUES(1,'a'),(2,'b'); UPDATE v SET k=k+10,v=v||'!'; BEGIN; DROP VIEW v; DELETE FROM t; ROLLBACK;").unwrap();
    drop(conn);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("SQL view connection retained cluster after close"),
    };
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM v ORDER BY k"),
        vec![vec![json!(11), json!("a!")], vec![json!(12), json!("b!")]]
    );
    assert_eq!(
        conn.execute("INSERT INTO v VALUES(13,'b!')")
            .unwrap_err()
            .sqlite_extended_result_code(),
        2067
    );
    conn.execute(
        "DELETE FROM v WHERE k=11; INSERT INTO v VALUES(13,'c'); UPDATE v SET v='B' WHERE k=12",
    )
    .unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t ORDER BY v"),
        vec![vec![json!(12), json!("B")], vec![json!(13), json!("c")]]
    );
    assert_clean(&conn);
}
