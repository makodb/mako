use super::*;
use std::path::Path;

#[path = "vacuum_target_cancellation.rs"]
mod target_cancellation;

fn check_target_cancellation(mode: target_cancellation::Mode) {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend, 1, [112; 16]);
    db.initialize().unwrap();
    target_cancellation::check_export(&db.connect().unwrap(), &std::env::temp_dir(), mode);
}

#[test]
fn native_export_interrupt_during_index_build() {
    check_target_cancellation(target_cancellation::Mode::Interrupt);
}

#[test]
fn native_export_progress_cancel_during_index_build() {
    check_target_cancellation(target_cancellation::Mode::Progress);
}

#[test]
fn native_export_progress_during_index_build_can_continue() {
    check_target_cancellation(target_cancellation::Mode::Continue);
}

fn output(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(name);
    assert!(!path.exists(), "export history must be fresh");
    path
}
fn export_sql(path: &Path) -> String {
    format!(
        "VACUUM INTO '{}'",
        path.to_str().unwrap().replace('\'', "''")
    )
}
fn sqlite(path: &Path, sql: &str, expected: Value) {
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
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            expected
        );
    }
}

#[test]
fn export_snapshot_is_stable_during_a_native_writer_and_after_restart() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend.clone(), 1, [110; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA page_size=512; PRAGMA auto_vacuum=2; CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT); CREATE INDEX i ON t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<80) INSERT INTO t SELECT x,printf('%02000d',x) FROM n").unwrap();
    let writer = db.connect().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    conn.set_progress_handler(
        128,
        Some(Box::new(move || {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                writer
                    .execute("INSERT INTO t VALUES(81,'later'); PRAGMA user_version=77")
                    .unwrap();
            }
            false
        })),
    );
    let path = output("native-snapshot.db");
    let result = conn.execute(export_sql(&path));
    conn.set_progress_handler(0, None);
    result.unwrap();
    assert!(calls.load(Ordering::SeqCst) > 0);
    sqlite(
        &path,
        "SELECT count(*) AS n,sum(id) AS total FROM t INDEXED BY i",
        json!([{"n":80,"total":3240}]),
    );
    sqlite(&path, "PRAGMA user_version", json!([{"user_version":0}]));
    sqlite(&path, "PRAGMA auto_vacuum", json!([{"auto_vacuum":2}]));
    sqlite(
        &path,
        "PRAGMA integrity_check",
        json!([{"integrity_check":"ok"}]),
    );
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), [vec![json!(81)]]);
    drop(conn);
    drop(db);
    let backend = Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL retained backend"));
    let db = Database::new(Arc::new(backend.reopen()), 1, [110; 16]);
    db.initialize().unwrap();
    let readonly = db.connect_readonly().unwrap();
    let after = output("native-after-restart.db");
    readonly.execute(export_sql(&after)).unwrap();
    sqlite(
        &after,
        "SELECT count(*) AS n,sum(id) AS total FROM t",
        json!([{"n":81,"total":3321}]),
    );
    sqlite(&after, "PRAGMA user_version", json!([{"user_version":77}]));
    sqlite(
        &after,
        "PRAGMA integrity_check",
        json!([{"integrity_check":"ok"}]),
    );
}

#[test]
fn cancelled_native_export_releases_its_source_transaction() {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend, 1, [111; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x FROM n").unwrap();
    conn.set_progress_handler(128, Some(Box::new(|| true)));
    let error = conn
        .execute(export_sql(&output("native-cancelled.db")))
        .unwrap_err();
    conn.set_progress_handler(0, None);
    assert!(
        matches!(error, turso_core::LimboError::Interrupt),
        "{error:?}"
    );
    assert!(conn.get_auto_commit());
    conn.execute("INSERT INTO t VALUES(201)").unwrap();
    let path = output("native-after-cancel.db");
    conn.execute(export_sql(&path)).unwrap();
    sqlite(
        &path,
        "SELECT count(*) AS n,sum(v) AS total FROM t",
        json!([{"n":201,"total":20301}]),
    );
    sqlite(
        &path,
        "PRAGMA integrity_check",
        json!([{"integrity_check":"ok"}]),
    );
}
