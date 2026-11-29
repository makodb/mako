//! Fresh-process SQL histories over durable Mako participants.
use mako_kv::{Backend, Outcome, TransactionId};
use mako_sql::{Connection, Database};
use serde_json::{json, Value};
use std::sync::Arc;

// Share the established process ownership and failed-directory preservation.
#[allow(dead_code)]
#[path = "../../../crates/mako-kv/tests/support/mod.rs"]
mod support;
impl Backend for support::Cluster {
    fn ready(&self) -> bool {
        self.backend.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin()
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.backend.resolve(id)
    }
}
#[test]
fn child_node() {
    support::child_node();
}
fn database() -> Database {
    let db = Database::new(Arc::new(support::Cluster::new()), 1, [7; 16]);
    db.initialize().unwrap();
    db
}
fn query(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut stmt = conn.prepare(sql).unwrap();
    let mut rows = Vec::new();
    stmt.run_with_row_callback(|row| {
        rows.push(
            row.get_values()
                .map(|v| match v {
                    turso_core::Value::Null => Value::Null,
                    turso_core::Value::Numeric(turso_core::Numeric::Integer(v)) => json!(v),
                    turso_core::Value::Numeric(turso_core::Numeric::Float(v)) => {
                        json!(f64::from(*v))
                    }
                    turso_core::Value::Text(v) => json!(v.as_str()),
                    turso_core::Value::Blob(v) => json!(v.as_slice()),
                })
                .collect(),
        );
        Ok(())
    })
    .unwrap();
    rows
}

#[test]
fn ordinary_tables_indexes_and_reopened_connections_use_mako_records() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT, quantity INTEGER)")
        .unwrap();
    conn.execute("CREATE INDEX names ON items(name COLLATE NOCASE, quantity DESC)")
        .unwrap();
    conn.execute("INSERT INTO items VALUES(1,'alpha',3),(2,'ALPHA',8),(3,'beta',2),(4,NULL,1)")
        .unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT id,name,quantity FROM items ORDER BY name COLLATE NOCASE,quantity DESC"
        ),
        vec![
            vec![json!(4), Value::Null, json!(1)],
            vec![json!(2), json!("ALPHA"), json!(8)],
            vec![json!(1), json!("alpha"), json!(3)],
            vec![json!(3), json!("beta"), json!(2)]
        ]
    );
    assert_eq!(query(&conn, "SELECT id FROM items INDEXED BY names WHERE name='aLpHa' COLLATE NOCASE ORDER BY quantity DESC"), vec![vec![json!(2)],vec![json!(1)]]);
    conn.execute("UPDATE items SET quantity=9 WHERE id=1")
        .unwrap();
    conn.execute("DELETE FROM items WHERE id=3").unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(query(&reopened, "SELECT id FROM items INDEXED BY names WHERE name='alpha' COLLATE NOCASE ORDER BY quantity DESC"), vec![vec![json!(1)],vec![json!(2)]]);
    assert_eq!(
        query(&reopened, "SELECT count(*) FROM items"),
        vec![vec![json!(3)]]
    );
}

#[test]
fn sql_savepoints_constraints_and_schema_rollback_share_the_mako_transaction() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value TEXT UNIQUE)")
        .unwrap();
    conn.execute("BEGIN").unwrap();
    conn.execute("INSERT INTO t VALUES(1,'one')").unwrap();
    conn.execute("SAVEPOINT nested").unwrap();
    conn.execute("INSERT INTO t VALUES(2,'two')").unwrap();
    conn.execute("CREATE TABLE discarded(id INTEGER)").unwrap();
    conn.execute("ROLLBACK TO nested").unwrap();
    conn.execute("RELEASE nested").unwrap();
    assert!(conn.execute("INSERT INTO t VALUES(3,'one')").is_err());
    conn.execute("COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!("one")]]
    );
    assert!(conn.prepare("SELECT * FROM discarded").is_err());
    conn.execute("BEGIN").unwrap();
    conn.execute("ALTER TABLE t ADD COLUMN extra INTEGER")
        .unwrap();
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!("one")]]
    );
}

#[test]
fn concurrent_sql_writers_update_disjoint_values_without_a_database_writer_lock() {
    let db = database();
    let setup = db.connect().unwrap();
    setup
        .execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    setup.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    drop(setup);
    let left = db.connect().unwrap();
    let right = db.connect().unwrap();
    left.execute("BEGIN").unwrap();
    right.execute("BEGIN").unwrap();
    left.execute("UPDATE t SET value=value+1 WHERE id=1")
        .unwrap();
    right
        .execute("UPDATE t SET value=value+2 WHERE id=2")
        .unwrap();
    left.execute("COMMIT").unwrap();
    right.execute("COMMIT").unwrap();
    assert_eq!(
        query(&left, "SELECT * FROM t ORDER BY id"),
        vec![vec![json!(1), json!(11)], vec![json!(2), json!(22)]]
    );
}

#[test]
fn sql_scans_cross_logical_node_splits_and_reverse_after_deletion() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("CREATE INDEX ordered ON t(value DESC)")
        .unwrap();
    let values = (0..120)
        .map(|n| format!("({n},{})", 119 - n))
        .collect::<Vec<_>>()
        .join(",");
    conn.execute(format!("INSERT INTO t VALUES {values}"))
        .unwrap();
    let expected: Vec<_> = (0..120).map(|n| vec![json!(n)]).collect();
    assert_eq!(
        query(
            &conn,
            "SELECT id FROM t INDEXED BY ordered ORDER BY value DESC"
        ),
        expected
    );
    conn.execute("DELETE FROM t WHERE id%2=0").unwrap();
    let expected: Vec<_> = (0..120)
        .rev()
        .filter(|n| n % 2 == 1)
        .map(|n| vec![json!(n)])
        .collect();
    assert_eq!(
        query(
            &conn,
            "SELECT id FROM t INDEXED BY ordered ORDER BY value ASC"
        ),
        expected
    );
    assert_eq!(
        query(&conn, "SELECT count(*) FROM t"),
        vec![vec![json!(60)]]
    );
}

#[test]
fn sql_writer_commit_keeps_sibling_reader_base_and_own_committed_effects() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    let observer = db.connect().unwrap();
    let mut reader = conn.prepare("SELECT id,value FROM t ORDER BY id").unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    conn.execute("INSERT INTO t VALUES(3,30)").unwrap();
    assert_eq!(
        query(&observer, "SELECT count(*) FROM t"),
        vec![vec![json!(3)]]
    );
    observer
        .execute("UPDATE t SET value=21 WHERE id=2")
        .unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), 20);
    assert_eq!(
        query(&conn, "SELECT value FROM t WHERE id=2"),
        vec![vec![json!(20)]]
    );
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 3);
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Done
    ));
    drop(reader);
    assert_eq!(
        query(&conn, "SELECT value FROM t WHERE id=2"),
        vec![vec![json!(21)]]
    );
}

#[test]
fn sql_explicit_commit_and_rollback_keep_original_read_cursors() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    let observer = db.connect().unwrap();
    for terminal in ["COMMIT", "ROLLBACK"] {
        eprintln!("retained SQL reader across {terminal}");
        conn.execute("BEGIN").unwrap();
        let mut reader = conn.prepare("SELECT id,value FROM t ORDER BY id").unwrap();
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Row
        ));
        let before = query(&conn, "SELECT value FROM t WHERE id=2")[0][0]
            .as_i64()
            .unwrap();
        conn.execute(terminal).unwrap();
        observer
            .execute("UPDATE t SET value=value+1 WHERE id=2")
            .unwrap();
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Row
        ));
        assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), before);
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Done
        ));
        drop(reader);
    }
}

#[test]
fn stale_sql_write_begin_refuses_even_a_zero_row_update_without_losing_the_reader() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1)").unwrap();
    let other = db.connect().unwrap();
    conn.execute("BEGIN").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    other.execute("INSERT INTO t VALUES(2)").unwrap();
    assert!(matches!(
        conn.execute("UPDATE t SET id=id WHERE id=99"),
        Err(turso_core::LimboError::BusySnapshot)
    ));
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_sql_commit_reply_retains_identity_and_never_replays_the_update() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    conn.execute("INSERT INTO t VALUES(1,0)").unwrap();
    conn.execute("BEGIN").unwrap();
    conn.execute("UPDATE t SET value=value+1 WHERE id=1")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn.last_storage_error().expect("saved completion error");
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    assert_eq!(
        db.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    assert!(conn
        .execute("UPDATE t SET value=value+1 WHERE id=1")
        .is_err());
    let check = db.connect().unwrap();
    assert_eq!(query(&check, "SELECT value FROM t"), vec![vec![json!(1)]]);
}

#[cfg(feature = "test-hooks")]
#[test]
fn uncertain_initialization_exposes_the_original_transaction_for_resolution() {
    let db = Database::new(Arc::new(support::Cluster::new()), 1, [7; 16]);
    mako_kv::runtime::drop_next_commit_reply();
    let error = db
        .initialize()
        .unwrap_err()
        .storage
        .expect("initialization identity");
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    assert_eq!(
        db.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*) FROM sqlite_schema"),
        vec![vec![json!(0)]]
    );
}

#[test]
fn mixed_numeric_binary_and_long_index_ordering_matches_pinned_sqlite() {
    let binary = std::env::var("MAKO_SQLITE_ORACLE")
        .expect("set MAKO_SQLITE_ORACLE to the pinned SQLite oracle");
    let pin = include_str!("../../../dependencies/sqlite-oracle/pin.toml");
    let field = |name: &str| {
        pin.lines()
            .find(|line| line.starts_with(&format!("{name} = ")))
            .unwrap()
            .split('"')
            .nth(1)
            .unwrap()
    };
    let identity = std::process::Command::new(&binary)
        .arg("--version")
        .output()
        .unwrap();
    assert!(identity.status.success());
    assert!(String::from_utf8(identity.stdout)
        .unwrap()
        .starts_with(&format!("{} {} ", field("version"), field("source_id"))));
    let setup = "CREATE TABLE t(id INTEGER PRIMARY KEY,value);
        INSERT INTO t VALUES(1,NULL),(2,-9223372036854775808),
        (3,-9007199254740993),(4,-9007199254740992.0),(5,-1),(6,-1.0),
        (7,0),(8,0.0),(9,0.5),(10,1),(11,1.0),(12,9007199254740992),
        (13,9007199254740993),(14,9007199254740992.0),(15,9223372036854775807),
        (16,9223372036854775808.0),(17,-1e999),(18,1e999),
        (19,'alpha'),(20,'ALPHA'),(21,'alpha '),(22,''),(23,'1'),
        (24,X''),(25,X'0000'),(26,X'ff'),
        (27,replace(hex(zeroblob(700)),'00','Ab')),
        (28,replace(hex(zeroblob(700)),'00','ab')),(29,NULL);
        CREATE INDEX binary_values ON t(value COLLATE BINARY);
        CREATE INDEX nocase_values ON t(value COLLATE NOCASE);
        CREATE INDEX rtrim_values ON t(value COLLATE RTRIM);";
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(setup).unwrap();
    for sql in [
        "SELECT id AS row FROM t INDEXED BY binary_values ORDER BY value COLLATE BINARY,id",
        "SELECT id AS row FROM t INDEXED BY nocase_values ORDER BY value COLLATE NOCASE DESC,id DESC",
        "SELECT id AS row FROM t INDEXED BY rtrim_values ORDER BY value COLLATE RTRIM,id",
        "SELECT id AS row FROM t INDEXED BY binary_values WHERE value>=9007199254740993 ORDER BY value,id",
        "SELECT id AS row FROM t INDEXED BY binary_values WHERE value=1 ORDER BY id",
        "SELECT id AS row FROM t INDEXED BY nocase_values WHERE value='ALPHA' COLLATE NOCASE ORDER BY id",
        "SELECT id AS row FROM t INDEXED BY rtrim_values WHERE value='alpha' COLLATE RTRIM ORDER BY id",
    ] {
        let output = std::process::Command::new(&binary).args(["--bail", "--json", ":memory:", &format!("{setup}{sql}")]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let oracle: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        let expected: Vec<Vec<Value>> = oracle.into_iter().map(|row| vec![row["row"].clone()]).collect();
        assert_eq!(query(&conn, sql), expected, "{sql}");
    }
}
