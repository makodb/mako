use super::*;
use mako_sql::JournalPolicy;
use turso_core::StepResult;

#[test]
fn sql_temp_is_private_and_does_not_reserve_a_main_writer() {
    for policy in [JournalPolicy::Wal, JournalPolicy::Rollback] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        for mode in ["MEMORY", "FILE"] {
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA temp_store={mode}; CREATE TABLE IF NOT EXISTS t(k INTEGER PRIMARY KEY); CREATE TEMP TABLE t(k INTEGER PRIMARY KEY); CREATE INDEX temp.by_k ON t(k DESC); INSERT INTO temp.t VALUES(20),(21)")).unwrap();
            let owner = db.connect().unwrap();
            owner.execute("BEGIN IMMEDIATE").unwrap();
            conn.execute("CREATE TEMP TABLE composite(a TEXT,b INTEGER,PRIMARY KEY(a,b)) WITHOUT ROWID; INSERT INTO composite VALUES('x',1),('x',2); BEGIN; INSERT INTO temp.t VALUES(22); COMMIT").unwrap();
            owner.execute("ROLLBACK").unwrap();
            assert_eq!(
                query(&conn, "SELECT k FROM t ORDER BY k"),
                vec![vec![json!(20)], vec![json!(21)], vec![json!(22)]]
            );
            assert!(query(&owner, "SELECT * FROM t").is_empty());
            assert!(owner.prepare("SELECT * FROM composite").is_err());
            owner
                .execute("CREATE TEMP TABLE t(k); INSERT INTO t VALUES(99)")
                .unwrap();
            assert_eq!(query(&owner, "SELECT * FROM t"), vec![vec![json!(99)]]);
            drop(conn);
            assert!(db
                .connect()
                .unwrap()
                .prepare("SELECT * FROM composite")
                .is_err());
            assert_clean(&owner);
        }
    }
}

#[test]
fn sql_temp_savepoints_restore_rows_indexes_and_schema() {
    let db = database();
    for mode in ["MEMORY", "FILE"] {
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA temp_store={mode}; CREATE TABLE IF NOT EXISTS kept(k INTEGER); SAVEPOINT outer; CREATE TEMP TABLE discarded(k); INSERT INTO discarded VALUES(1); ROLLBACK TO outer; RELEASE outer")).unwrap();
        assert!(conn.prepare("SELECT * FROM discarded").is_err());
        conn.execute("CREATE TEMP TABLE t(k INTEGER PRIMARY KEY,n INTEGER UNIQUE); INSERT INTO t VALUES(1,10); BEGIN; INSERT INTO kept VALUES(7); INSERT INTO t VALUES(2,20); SAVEPOINT s; CREATE TEMP TABLE discarded(k); DROP TABLE t; ROLLBACK TO s; RELEASE s").unwrap();
        assert!(conn.prepare("SELECT * FROM discarded").is_err());
        assert_eq!(
            conn.execute("INSERT INTO t VALUES(3,30),(4,20)")
                .unwrap_err()
                .sqlite_extended_result_code(),
            2067
        );
        assert!(!conn.get_auto_commit());
        assert_eq!(
            query(&conn, "SELECT k,n FROM t ORDER BY k"),
            vec![vec![json!(1), json!(10)], vec![json!(2), json!(20)]]
        );
        conn.execute(
            "COMMIT; BEGIN; ALTER TABLE t ADD COLUMN x INTEGER DEFAULT 9; DROP TABLE t; ROLLBACK",
        )
        .unwrap();
        assert_eq!(
            query(&conn, "SELECT count(*) FROM pragma_table_info('t')"),
            vec![vec![json!(2)]]
        );
        assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
        let peer = db.connect().unwrap();
        assert_eq!(
            query(&peer, "SELECT DISTINCT k FROM kept"),
            vec![vec![json!(7)]]
        );
        assert_clean(&peer);
    }
}

#[test]
fn sql_temp_writes_preserve_readonly_main_and_query_only() {
    let db = database();
    db.connect()
        .unwrap()
        .execute("CREATE TABLE t(k); INSERT INTO t VALUES(1)")
        .unwrap();
    for mode in ["MEMORY", "FILE"] {
        let ro = db.connect_readonly().unwrap();
        ro.execute(format!("PRAGMA temp_store={mode}; CREATE TEMP TABLE scratch(k); INSERT INTO scratch VALUES(2); BEGIN; INSERT INTO scratch VALUES(3); COMMIT")).unwrap();
        assert_eq!(
            ro.execute("INSERT INTO main.t VALUES(4)")
                .unwrap_err()
                .sqlite_extended_result_code(),
            8
        );
        ro.execute("PRAGMA query_only=ON").unwrap();
        assert_eq!(
            ro.execute("INSERT INTO scratch VALUES(4)")
                .unwrap_err()
                .sqlite_extended_result_code(),
            8
        );
        ro.execute("PRAGMA query_only=OFF; INSERT INTO scratch VALUES(4)")
            .unwrap();
        assert_eq!(
            query(&ro, "SELECT sum(k) FROM scratch"),
            vec![vec![json!(9)]]
        );
        assert_eq!(query(&ro, "SELECT * FROM main.t"), vec![vec![json!(1)]]);
        assert_clean(&ro);
    }
}

#[test]
fn sql_temp_rollback_of_returning_writer_releases_its_statement_journal() {
    let db = database();
    db.connect()
        .unwrap()
        .execute("CREATE TABLE t(k INTEGER PRIMARY KEY)")
        .unwrap();
    for mode in ["MEMORY", "FILE"] {
        for action in ["rollback", "rollback_to", "interrupt"] {
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA temp_store={mode}; CREATE TEMP TABLE scratch(k INTEGER PRIMARY KEY); CREATE TEMP TRIGGER copy BEFORE INSERT ON main.t BEGIN INSERT INTO scratch VALUES(NEW.k); END; BEGIN; SAVEPOINT before_rows")).unwrap();
            let mut writer = conn
                .prepare("INSERT INTO main.t VALUES(1),(2) RETURNING k")
                .unwrap();
            assert!(matches!(writer.step().unwrap(), StepResult::Row));
            match action {
                "rollback" => conn.execute("ROLLBACK").unwrap(),
                "rollback_to" => conn.execute("ROLLBACK TO before_rows").unwrap(),
                "interrupt" => {
                    writer.interrupt();
                    assert!(matches!(writer.step().unwrap(), StepResult::Interrupt));
                }
                _ => unreachable!(),
            }
            writer.reset().unwrap();
            drop(writer);
            if conn.get_auto_commit() {
                conn.execute("BEGIN").unwrap();
            }
            conn.execute("INSERT INTO scratch VALUES(9),(10); COMMIT")
                .unwrap();
            assert_eq!(
                query(&conn, "SELECT k FROM scratch ORDER BY k"),
                vec![vec![json!(9)], vec![json!(10)]],
                "{mode} {action}"
            );
            let peer = db.connect().unwrap();
            assert!(query(&peer, "SELECT * FROM t").is_empty());
            assert_clean(&peer);
        }
    }
}

#[test]
fn sql_temp_is_discarded_on_engine_restart_while_main_effects_survive() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE) WITHOUT ROWID; CREATE TEMP TABLE scratch(k,v); CREATE TEMP TRIGGER copy AFTER INSERT ON scratch BEGIN INSERT INTO t VALUES(NEW.k,NEW.v); END; BEGIN; INSERT INTO scratch VALUES(1,'a'),(2,'b'); COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*) FROM scratch"),
        vec![vec![json!(2)]]
    );
    drop(conn);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("TEMP connection retained cluster after close"),
    };
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t ORDER BY k"),
        vec![vec![json!(1), json!("a")], vec![json!(2), json!("b")]]
    );
    assert!(conn.prepare("SELECT * FROM scratch").is_err());
    assert!(query(&conn, "SELECT name FROM sqlite_schema WHERE type='trigger'").is_empty());
    assert_clean(&conn);
}

#[test]
fn sql_temp_metadata_and_active_cursors_keep_private_ownership() {
    let db = database();
    db.connect()
        .unwrap()
        .execute("CREATE TABLE t(k); INSERT INTO t VALUES(10),(20)")
        .unwrap();
    for (mode, next) in [("MEMORY", "FILE"), ("FILE", "MEMORY")] {
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA temp_store={mode}; CREATE TEMP TABLE scratch(k); INSERT INTO scratch VALUES(1),(2); PRAGMA temp.user_version=17; PRAGMA temp.application_id=29")).unwrap();
        for (sql, expected) in [
            ("PRAGMA temp.user_version", json!(17)),
            ("PRAGMA temp.application_id", json!(29)),
            ("PRAGMA main.user_version", json!(0)),
            ("PRAGMA main.application_id", json!(0)),
            ("PRAGMA temp.synchronous", json!(0)),
            ("PRAGMA temp.locking_mode", json!("exclusive")),
            ("PRAGMA temp.integrity_check", json!("ok")),
        ] {
            assert_eq!(query(&conn, sql), vec![vec![expected]], "{mode}: {sql}");
        }
        assert_eq!(
            query(&conn, "PRAGMA temp.wal_checkpoint"),
            vec![vec![json!(0), json!(-1), json!(-1)]]
        );
        let mut reader = conn.prepare("SELECT k FROM scratch").unwrap();
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        conn.execute("SELECT 1").unwrap();
        conn.execute(format!("PRAGMA temp_store={mode}")).unwrap();
        assert_eq!(
            conn.execute(format!("PRAGMA temp_store={next}"))
                .unwrap_err()
                .sqlite_result_code(),
            1
        );
        assert_eq!(
            conn.execute("PRAGMA temp.wal_checkpoint")
                .unwrap_err()
                .sqlite_result_code(),
            6
        );
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        reader.reset().unwrap();
        drop(reader);
        let mut main_reader = conn.prepare("SELECT k FROM main.t").unwrap();
        assert!(matches!(main_reader.step().unwrap(), StepResult::Row));
        conn.execute(format!("PRAGMA temp_store={next}")).unwrap();
        assert!(conn.prepare("SELECT * FROM scratch").is_err());
        assert!(matches!(main_reader.step().unwrap(), StepResult::Row));
        main_reader.reset().unwrap();
        assert_eq!(
            query(&conn, "PRAGMA temp.user_version"),
            vec![vec![json!(0)]]
        );
        assert_clean(&conn);
    }
}
