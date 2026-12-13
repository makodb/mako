use super::*;
use serde_json::{json, Value as Json};
use std::path::{Path, PathBuf};

#[path = "vacuum_into_io_model.rs"]
mod io_faults;

#[path = "vacuum_into_cancel_model.rs"]
mod target_cancel;

struct ExportDirectory {
    path: PathBuf,
    keep: bool,
}
impl ExportDirectory {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let configured = std::env::var_os("MAKO_SQL_EXPORT_TEST_ROOT");
        let base = configured
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "mako-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&path).unwrap();
        Self {
            path,
            keep: configured.is_some(),
        }
    }
    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}
impl Drop for ExportDirectory {
    fn drop(&mut self) {
        if !self.keep {
            std::fs::remove_dir_all(&self.path).unwrap();
        }
    }
}

fn export_sql(path: &Path) -> String {
    format!(
        "VACUUM INTO '{}'",
        path.to_str().unwrap().replace('\'', "''")
    )
}

fn open_export(path: &Path) -> Arc<turso_core::Connection> {
    let database = turso_core::Database::open(
        Arc::new(turso_core::io::PlatformIO::new().unwrap()),
        path.to_str().unwrap(),
        turso_core::OpenOptions::new(Arc::new(turso_sqlite::SqliteDialect))
            .flags(turso_core::OpenFlags::ReadOnly)
            .db_opts(
                turso_core::DatabaseOpts::new()
                    .with_without_rowid(true)
                    .with_autovacuum(true),
            ),
    )
    .unwrap();
    database
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap()
}

fn rows(connection: &Arc<turso_core::Connection>, sql: &str) -> Vec<Vec<Json>> {
    let mut result = Vec::new();
    connection
        .prepare(sql)
        .unwrap()
        .run_with_row_callback(|row| {
            result.push(
                row.get_values()
                    .map(|value| match value {
                        Value::Numeric(Numeric::Integer(value)) => json!(value),
                        Value::Text(value) => json!(value.as_str().unwrap()),
                        Value::Null => Json::Null,
                        other => panic!("unexpected result {other:?}"),
                    })
                    .collect(),
            );
            Ok(())
        })
        .unwrap();
    result
}

fn sqlite_check(path: &Path, sql: &str, expected: Json) {
    // Ordinary Cargo runs check the file through Turso. Qualification supplies
    // the pinned SQLite CLI and requires these independent comparisons too.
    if let Some(binary) = std::env::var_os("MAKO_SQLITE_ORACLE") {
        let output = std::process::Command::new(binary)
            .arg("-json")
            .arg(path)
            .arg(sql)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: Json = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, expected, "{sql}");
    }
}

#[test]
fn exports_tables_indexes_schema_and_format_as_a_sqlite_file() {
    let directory = ExportDirectory::new();
    for mode in [0, 1, 2] {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA page_size=1024; PRAGMA auto_vacuum={mode}; CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,v TEXT); CREATE INDEX i ON t(v); INSERT INTO t VALUES(3,'café'),(7,'seven'),(9,'discard'); DELETE FROM t WHERE id=9; CREATE TABLE audit(v); CREATE VIEW visible AS SELECT id,v FROM t; CREATE TRIGGER inserted AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(NEW.v); END; CREATE TABLE wr(a TEXT,b INTEGER,PRIMARY KEY(a,b)) WITHOUT ROWID; INSERT INTO wr VALUES('z',2),('a',1); CREATE INDEX wr_i ON wr(b); PRAGMA user_version=-7; PRAGMA application_id=42; PRAGMA page_size=512")).unwrap();
        let schema = integers(&conn, "PRAGMA schema_version")[0][0];
        let changes = conn.total_changes();
        let path = directory.file(&format!("mode-{mode}.db"));
        conn.execute(export_sql(&path)).unwrap();
        assert!(conn.get_auto_commit());
        assert_eq!(conn.total_changes(), changes);
        assert_eq!(integers(&conn, "PRAGMA schema_version"), [vec![schema]]);
        assert_eq!(integers(&conn, "PRAGMA page_size"), [vec![1024]]);
        let header = std::fs::read(&path).unwrap();
        assert_eq!(&header[..16], b"SQLite format 3\0");
        assert_eq!(u16::from_be_bytes(header[16..18].try_into().unwrap()), 512);
        let exported = open_export(&path);
        assert_eq!(
            rows(&exported, "SELECT id,v FROM visible ORDER BY id"),
            [
                vec![json!(3), json!("café")],
                vec![json!(7), json!("seven")]
            ]
        );
        assert_eq!(
            rows(&exported, "SELECT count(*) FROM audit"),
            [vec![json!(0)]]
        );
        assert_eq!(
            rows(&exported, "SELECT seq FROM sqlite_sequence WHERE name='t'"),
            [vec![json!(9)]]
        );
        assert_eq!(rows(&exported, "PRAGMA user_version"), [vec![json!(-7)]]);
        assert_eq!(rows(&exported, "PRAGMA application_id"), [vec![json!(42)]]);
        assert_eq!(
            rows(&exported, "PRAGMA schema_version"),
            [vec![json!(schema + 1)]]
        );
        assert_eq!(rows(&exported, "PRAGMA auto_vacuum"), [vec![json!(mode)]]);
        assert_eq!(
            rows(&exported, "PRAGMA integrity_check"),
            [vec![json!("ok")]]
        );
        drop(exported);
        sqlite_check(
            &path,
            "SELECT id,v FROM visible ORDER BY id",
            json!([{"id":3,"v":"café"},{"id":7,"v":"seven"}]),
        );
        sqlite_check(
            &path,
            "SELECT a,b FROM wr INDEXED BY wr_i ORDER BY b",
            json!([{"a":"a","b":1},{"a":"z","b":2}]),
        );
        sqlite_check(
            &path,
            "PRAGMA integrity_check",
            json!([{"integrity_check":"ok"}]),
        );
        sqlite_check(
            &path,
            "INSERT INTO t(v) VALUES('later'); SELECT id,v FROM t WHERE v='later'",
            json!([{"id":10,"v":"later"}]),
        );
        assert_eq!(integers(&conn, "SELECT count(*) FROM t"), [vec![2]]);
    }
}

#[test]
fn exports_readonly_sources_and_preserves_existing_destination_files() {
    let directory = ExportDirectory::new();
    let (_, db) = database();
    db.connect()
        .unwrap()
        .execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    let conn = db.connect_readonly().unwrap();
    let path = directory.file("readonly.db");
    conn.execute(export_sql(&path)).unwrap();
    assert_eq!(
        rows(&open_export(&path), "SELECT v FROM t"),
        [vec![json!(42)]]
    );
    let existing = std::fs::read(&path).unwrap();
    assert!(conn.execute(export_sql(&path)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), existing);
    assert!(conn.get_auto_commit());
    assert_eq!(integers(&conn, "SELECT v FROM t"), [vec![42]]);
}

#[test]
fn exports_overflow_and_interior_pages_across_pointer_map_boundaries() {
    let directory = ExportDirectory::new();
    for mode in [1, 2] {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA page_size=512; PRAGMA auto_vacuum={mode}; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); CREATE INDEX i ON t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<80) INSERT INTO t SELECT x,printf('%05000d',x) FROM n")).unwrap();
        let path = directory.file(&format!("overflow-{mode}.db"));
        conn.execute(export_sql(&path)).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 512 * 208);
        sqlite_check(
            &path,
            "PRAGMA integrity_check",
            json!([{"integrity_check":"ok"}]),
        );
        sqlite_check(
            &path,
            "SELECT count(*) AS n,sum(id) AS total FROM t INDEXED BY i",
            json!([{"n":80,"total":3240}]),
        );
        if let Some(binary) = std::env::var_os("MAKO_SQLITE_ORACLE") {
            let output = std::process::Command::new(binary)
                .arg(&path)
                .arg("DELETE FROM t WHERE id%2=0; PRAGMA incremental_vacuum")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            sqlite_check(
                &path,
                "PRAGMA integrity_check",
                json!([{"integrity_check":"ok"}]),
            );
        }
        assert_eq!(integers(&conn, "SELECT count(*) FROM t"), [vec![80]]);
    }
}

#[test]
fn export_keeps_one_snapshot_while_another_connection_commits() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let directory = ExportDirectory::new();
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x FROM n").unwrap();
    let writer = db.connect().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    conn.set_progress_handler(
        128,
        Some(Box::new(move || {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                writer
                    .execute("UPDATE t SET v=v+1000; PRAGMA user_version=77")
                    .unwrap();
            }
            false
        })),
    );
    let path = directory.file("snapshot.db");
    let result = conn.execute(export_sql(&path));
    conn.set_progress_handler(0, None);
    result.unwrap();
    assert!(calls.load(Ordering::SeqCst) > 0);
    assert_eq!(
        rows(&open_export(&path), "SELECT count(*),sum(v) FROM t"),
        [vec![json!(200), json!(20100)]]
    );
    assert_eq!(
        rows(&open_export(&path), "PRAGMA user_version"),
        [vec![json!(0)]]
    );
    assert_eq!(integers(&conn, "SELECT sum(v) FROM t"), [vec![220100]]);
    sqlite_check(
        &path,
        "SELECT count(*) AS n,sum(v) AS total FROM t",
        json!([{"n":200,"total":20100}]),
    );
}

#[test]
fn export_cancellation_releases_source_and_allows_a_fresh_attempt() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let directory = ExportDirectory::new();
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x FROM n").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    conn.set_progress_handler(
        128,
        Some(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst) + 1 == 3
        })),
    );
    let error = conn
        .execute(export_sql(&directory.file("cancelled.db")))
        .unwrap_err();
    conn.set_progress_handler(0, None);
    assert!(
        matches!(error, mako_sql::LimboError::Interrupt),
        "{error:?}"
    );
    assert!(conn.get_auto_commit());
    assert_eq!(
        integers(&conn, "SELECT count(*),sum(v) FROM t"),
        [vec![200, 20100]]
    );
    let path = directory.file("after-cancel.db");
    conn.execute(export_sql(&path)).unwrap();
    sqlite_check(
        &path,
        "PRAGMA integrity_check",
        json!([{"integrity_check":"ok"}]),
    );
}

#[test]
fn attached_export_applies_pending_format_without_changing_source() {
    let directory = ExportDirectory::new();
    let backend = Arc::new(MemoryBackend::new([1]));
    let main = Database::new(backend.clone(), 1, [7; 16]);
    let other = Database::new(backend, 1, [8; 16]);
    main.initialize().unwrap();
    other.initialize().unwrap();
    other
        .connect()
        .unwrap()
        .execute("PRAGMA page_size=1024; CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    let main = main.with_catalog("other", &other).unwrap();
    let conn = main.connect().unwrap();
    conn.execute("ATTACH 'other' AS aux; PRAGMA page_size=512; PRAGMA auto_vacuum=2")
        .unwrap();
    let path = directory.file("attached.db");
    conn.execute(export_sql(&path).replacen("VACUUM INTO", "VACUUM aux INTO", 1))
        .unwrap();
    assert_eq!(
        rows(&open_export(&path), "PRAGMA page_size"),
        [vec![json!(512)]]
    );
    assert_eq!(
        rows(&open_export(&path), "PRAGMA auto_vacuum"),
        [vec![json!(2)]]
    );
    assert_eq!(integers(&conn, "PRAGMA aux.page_size"), [vec![1024]]);
    assert_eq!(integers(&conn, "PRAGMA aux.auto_vacuum"), [vec![0]]);
    sqlite_check(&path, "SELECT v FROM t", json!([{"v":42}]));
    let second = directory.file("attached-again.db");
    conn.execute(export_sql(&second).replacen("VACUUM INTO", "VACUUM aux INTO", 1))
        .unwrap();
    assert_eq!(
        rows(&open_export(&second), "PRAGMA page_size"),
        [vec![json!(512)]]
    );
    assert_eq!(
        rows(&open_export(&second), "PRAGMA auto_vacuum"),
        [vec![json!(2)]]
    );
}

#[test]
fn export_preserves_unknown_source_completion_identity() {
    use mako_kv::{Backend, ErrorKind, Outcome};
    let directory = ExportDirectory::new();
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    let path = directory.file("unknown.db");
    let mut export = conn.prepare(export_sql(&path)).unwrap();
    backend.lose_next_commit_reply();
    assert!(export.run_with_row_callback(|_| Ok(())).is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.execute("SELECT 1").is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(
        integers(&db.connect().unwrap(), "SELECT v FROM t"),
        [vec![42]]
    );
}

unsafe fn reverse_order(
    _: usize,
    left: &[u8],
    right: &[u8],
) -> turso_core::Result<std::cmp::Ordering> {
    Ok(right.cmp(left))
}

#[test]
fn export_retains_registered_index_collations() {
    let directory = ExportDirectory::new();
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.register_fallible_collation("reverse_order".into(), 0, reverse_order, None);
    conn.execute("CREATE TABLE t(v TEXT); CREATE INDEX i ON t(v COLLATE reverse_order); INSERT INTO t VALUES('a'),('c'),('b')").unwrap();
    let path = directory.file("collation.db");
    conn.execute(export_sql(&path)).unwrap();
    let exported = open_export(&path);
    exported.register_fallible_collation("reverse_order".into(), 0, reverse_order, None);
    assert_eq!(
        rows(
            &exported,
            "SELECT v FROM t INDEXED BY i ORDER BY v COLLATE reverse_order"
        ),
        [vec![json!("c")], vec![json!("b")], vec![json!("a")]]
    );
    assert_eq!(
        rows(&exported, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
}

#[test]
fn export_admission_and_output_errors_preserve_the_source_connection() {
    let directory = ExportDirectory::new();
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA page_size=1024; CREATE TABLE t(v); INSERT INTO t VALUES(1),(2); PRAGMA page_size=512").unwrap();
    let path = directory.file("transaction.db");
    conn.execute("BEGIN").unwrap();
    assert!(conn
        .execute(export_sql(&path))
        .unwrap_err()
        .to_string()
        .contains("within a transaction"));
    assert!(!path.exists());
    assert!(!conn.get_auto_commit());
    conn.execute("ROLLBACK").unwrap();
    let mut select = conn.prepare("SELECT v FROM t").unwrap();
    assert!(matches!(select.step().unwrap(), mako_sql::StepResult::Row));
    assert!(conn
        .execute(export_sql(&path))
        .unwrap_err()
        .to_string()
        .contains("statements in progress"));
    select.reset().unwrap();
    drop(select);
    conn.execute("PRAGMA query_only=1").unwrap();
    let error = conn.execute(export_sql(&path)).unwrap_err();
    assert!(matches!(error, mako_sql::LimboError::ReadOnly), "{error:?}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    assert!(conn.get_auto_commit());
    conn.execute("PRAGMA query_only=0").unwrap();
    assert!(conn.execute("VACUUM INTO NULL").is_err());
    assert!(conn
        .execute(export_sql(&directory.file("missing/output.db")))
        .is_err());
    assert!(conn.get_auto_commit());
    conn.execute(export_sql(&path)).unwrap();
    assert_eq!(
        rows(&open_export(&path), "PRAGMA page_size"),
        [vec![json!(512)]]
    );
    assert_eq!(integers(&conn, "SELECT sum(v) FROM t"), [vec![3]]);
}
