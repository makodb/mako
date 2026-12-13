//! Interrupt export after its destination begins comparing index keys.
use mako_sql::{Connection, Numeric, Value};
use std::path::Path;
use std::sync::Arc;

fn scalar(connection: &Arc<turso_core::Connection>, sql: &str) -> i64 {
    let mut values = Vec::new();
    connection
        .prepare(sql)
        .unwrap()
        .run_with_row_callback(|row| {
            match row.get_value(0) {
                Value::Numeric(Numeric::Integer(value)) => values.push(*value),
                value => panic!("expected integer: {value:?}"),
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(values.len(), 1);
    values[0]
}
fn export_sql(path: &Path) -> String {
    format!(
        "VACUUM INTO '{}'",
        path.to_str().unwrap().replace('\'', "''")
    )
}
fn open_export(path: &Path) -> Arc<turso_core::Connection> {
    turso_core::Database::open_file_with_flags(
        Arc::new(turso_core::io::PlatformIO::new().unwrap()),
        path.to_str().unwrap(),
        turso_core::OpenFlags::ReadOnly,
        turso_core::DatabaseOpts::new(),
        None,
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap()
    .connect(turso_core::ConnectOpts::new(
        turso_core::SessionRole::Superuser,
    ))
    .unwrap()
}
use std::cell::RefCell;
use std::sync::Weak;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Interrupt,
    Progress,
    Continue,
}
struct Probe {
    source: Weak<turso_core::Connection>,
    mode: Mode,
    armed: bool,
    comparisons: usize,
    progress_after_compare: usize,
}
thread_local! {
    static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
}
struct ClearProbe;
impl Drop for ClearProbe {
    fn drop(&mut self) {
        PROBE.with(|probe| *probe.borrow_mut() = None);
    }
}

unsafe fn compare_export_keys(
    _: usize,
    left: &[u8],
    right: &[u8],
) -> turso_core::Result<std::cmp::Ordering> {
    PROBE.with(|probe| {
        let mut probe = probe.borrow_mut();
        let probe = probe.as_mut().unwrap();
        if probe.armed {
            probe.comparisons += 1;
            if probe.mode == Mode::Interrupt && probe.comparisons == 1 {
                probe.source.upgrade().unwrap().interrupt();
            }
        }
    });
    Ok(left.cmp(right))
}

pub fn check_export(conn: &Connection, directory: &Path, mode: Mode) {
    PROBE.with(|probe| {
        *probe.borrow_mut() = Some(Probe {
            source: Arc::downgrade(conn),
            mode,
            armed: false,
            comparisons: 0,
            progress_after_compare: 0,
        });
    });
    let _clear = ClearProbe;
    conn.register_fallible_collation("cancel_export".into(), 0, compare_export_keys, None);
    conn.execute("CREATE TABLE t(v TEXT, extra INTEGER); CREATE INDEX i ON t(v COLLATE cancel_export); WITH RECURSIVE c(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM c WHERE n<512) INSERT INTO t SELECT printf('%04d',(n*3571)%1024),n FROM c").unwrap();
    let source_schema = scalar(conn, "PRAGMA schema_version");
    let changes = conn.total_changes();
    PROBE.with(|probe| probe.borrow_mut().as_mut().unwrap().armed = true);
    conn.set_progress_handler(
        1,
        Some(Box::new(|| {
            PROBE.with(|probe| {
                let mut probe = probe.borrow_mut();
                let probe = probe.as_mut().unwrap();
                if probe.armed && probe.comparisons != 0 {
                    probe.progress_after_compare += 1;
                    probe.mode == Mode::Progress
                } else {
                    false
                }
            })
        })),
    );
    let path = directory.join("cancelled.db");
    let result = conn.execute(export_sql(&path));
    conn.set_progress_handler(0, None);
    let (comparisons, progress) = PROBE.with(|probe| {
        let mut probe = probe.borrow_mut();
        let probe = probe.as_mut().unwrap();
        probe.armed = false;
        (probe.comparisons, probe.progress_after_compare)
    });
    eprintln!("{mode:?}: {result:?}, comparisons={comparisons}, progress={progress}");
    assert!(comparisons > 0, "the index comparison must run");
    assert!(conn.get_auto_commit());
    assert_eq!(scalar(conn, "SELECT count(*) FROM t"), 512);
    assert_eq!(scalar(conn, "PRAGMA schema_version"), source_schema);
    assert_eq!(conn.total_changes(), changes);
    if mode == Mode::Continue {
        result.unwrap();
        assert!(progress > 0);
        assert_eq!(scalar(&open_export(&path), "SELECT count(*) FROM t"), 512);
    } else {
        assert!(
            matches!(result, Err(mako_sql::LimboError::Interrupt)),
            "{result:?}"
        );
        assert!(
            comparisons <= 2,
            "cancellation allowed {comparisons} comparisons; SQLite stopped after one"
        );
        if mode == Mode::Progress {
            assert!(progress > 0);
        }
    }
    conn.execute("INSERT INTO t VALUES('fresh',513)").unwrap();
    let fresh = directory.join("fresh.db");
    conn.execute(export_sql(&fresh)).unwrap();
    assert_eq!(scalar(&open_export(&fresh), "SELECT count(*) FROM t"), 513);
    if let Some(binary) = std::env::var_os("MAKO_SQLITE_ORACLE") {
        let output = std::process::Command::new(binary)
            .arg("-json")
            .arg(&fresh)
            // The CLI does not have this process's custom collation callback.
            .arg("SELECT count(*) AS n FROM t NOT INDEXED")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
            serde_json::json!([{ "n": 513 }])
        );
    }
}
