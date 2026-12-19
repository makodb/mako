use super::*;

#[test]
fn vacuum_reprepares_idle_statements_and_preserves_retained_readers() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); CREATE INDEX i ON t(v); INSERT INTO t VALUES(1,10),(2,20)").unwrap();
    let reader = db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(integers(&reader, "SELECT sum(v) FROM t"), [vec![30]]);
    let mut select = conn
        .prepare("SELECT v FROM t INDEXED BY i ORDER BY v")
        .unwrap();
    let mut vacuum = conn.prepare("VACUUM").unwrap();
    conn.execute("CREATE INDEX additional ON t(v DESC)")
        .unwrap();
    let schema = integers(&conn, "PRAGMA schema_version")[0][0];
    conn.execute("DELETE FROM t WHERE id=1; PRAGMA auto_vacuum=2")
        .unwrap();
    vacuum.run_with_row_callback(|_| Ok(())).unwrap();
    assert_eq!(integers(&conn, "PRAGMA schema_version"), [vec![schema + 1]]);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![2]]);
    let mut rows = vec![];
    select
        .run_with_row_callback(|row| {
            rows.push(row.get_value(0).as_int().unwrap());
            Ok(())
        })
        .unwrap();
    assert_eq!(rows, [20]);
    assert_eq!(integers(&reader, "SELECT sum(v) FROM t"), [vec![30]]);
    reader.execute("COMMIT").unwrap();
    assert_eq!(integers(&reader, "SELECT sum(v) FROM t"), [vec![20]]);
    assert_eq!(integers(&reader, "PRAGMA auto_vacuum"), [vec![2]]);
}

#[test]
fn vacuum_checks_transactions_and_active_statements_before_write_admission() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(2)")
        .unwrap();
    for begin in ["BEGIN", "SAVEPOINT s"] {
        conn.execute(begin).unwrap();
        conn.execute("PRAGMA query_only=1").unwrap();
        let error = conn.execute("VACUUM").unwrap_err().to_string();
        assert!(
            error.contains("cannot VACUUM from within a transaction"),
            "{error}"
        );
        conn.execute("ROLLBACK; PRAGMA query_only=0").unwrap();
    }
    let mut statement = conn.prepare("SELECT * FROM t").unwrap();
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Row
    ));
    let error = conn.execute("VACUUM").unwrap_err().to_string();
    assert!(error.contains("SQL statements in progress"), "{error}");
    statement.reset().unwrap();
    conn.execute("VACUUM").unwrap();
    conn.execute("PRAGMA query_only=1").unwrap();
    assert!(matches!(
        conn.execute("VACUUM"),
        Err(mako_sql::LimboError::ReadOnly)
    ));
    conn.execute("VACUUM temp").unwrap();
}

#[test]
fn vacuum_applies_prepare_time_requests_across_attached_catalogs() {
    let backend = Arc::new(MemoryBackend::new([1]));
    let main = Database::new(backend.clone(), 1, [7; 16]);
    let aux = Database::new(backend, 1, [8; 16]);
    main.initialize().unwrap();
    aux.initialize().unwrap();
    let main = main.with_catalog("aux", &aux).unwrap();
    let conn = main.connect().unwrap();
    conn.execute("CREATE TABLE t(v); ATTACH 'aux' AS aux; CREATE TABLE aux.t(v)")
        .unwrap();
    drop(conn.prepare("PRAGMA main.auto_vacuum=2").unwrap());
    drop(conn.prepare("PRAGMA aux.page_size=512").unwrap());
    conn.execute("VACUUM aux").unwrap();
    assert_eq!(integers(&conn, "PRAGMA main.auto_vacuum"), [vec![0]]);
    assert_eq!(integers(&conn, "PRAGMA aux.auto_vacuum"), [vec![2]]);
    assert_eq!(integers(&conn, "PRAGMA aux.page_size"), [vec![4096]]);
    conn.execute("VACUUM main").unwrap();
    assert_eq!(integers(&conn, "PRAGMA main.auto_vacuum"), [vec![2]]);
    assert_eq!(
        integers(&aux.connect().unwrap(), "PRAGMA auto_vacuum"),
        [vec![2]]
    );
}

#[test]
fn vacuum_lost_commit_reply_keeps_one_outcome_and_fences_the_connection() {
    use mako_kv::{Backend, ErrorKind, Outcome};
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42); PRAGMA auto_vacuum=1")
        .unwrap();
    let mut vacuum = conn.prepare("VACUUM").unwrap();
    backend.lose_next_commit_reply();
    assert!(vacuum.run_with_row_callback(|_| Ok(())).is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(
        backend.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    assert!(conn.execute("SELECT * FROM t").is_err());
    let fresh = db.connect().unwrap();
    assert_eq!(integers(&fresh, "SELECT v FROM t"), [vec![42]]);
    assert_eq!(integers(&fresh, "PRAGMA auto_vacuum"), [vec![1]]);
}

struct VacuumInterrupt {
    connection: std::sync::Weak<turso_core::Connection>,
    calls: std::sync::atomic::AtomicUsize,
    at: std::sync::atomic::AtomicUsize,
}

unsafe fn interrupt_comparison(
    context: usize,
    left: &[u8],
    right: &[u8],
) -> turso_core::Result<std::cmp::Ordering> {
    use std::sync::atomic::Ordering;
    // Registration owns an Arc until its matching destructor runs.
    let control = unsafe { &*(context as *const VacuumInterrupt) };
    let call = control.calls.fetch_add(1, Ordering::SeqCst) + 1;
    if call == control.at.load(Ordering::SeqCst) {
        control.connection.upgrade().unwrap().interrupt();
    }
    Ok(left.cmp(right))
}

unsafe extern "C" fn drop_vacuum_interrupt(context: usize) {
    drop(unsafe { Arc::from_raw(context as *const VacuumInterrupt) });
}

#[test]
fn vacuum_interrupt_during_validation_preserves_rows_schema_and_cached_format() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_, db) = database();
    let conn = db.connect().unwrap();
    let control = Arc::new(VacuumInterrupt {
        connection: Arc::downgrade(conn.frontend()),
        calls: AtomicUsize::new(0),
        at: AtomicUsize::new(0),
    });
    conn.register_fallible_collation(
        "vacuum_order".into(),
        Arc::into_raw(control.clone()) as usize,
        interrupt_comparison,
        Some(drop_vacuum_interrupt),
    );
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT); CREATE INDEX i ON t(v COLLATE vacuum_order); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<20) INSERT INTO t SELECT x,printf('%02d',x) FROM n; PRAGMA auto_vacuum=1").unwrap();
    let schema = integers(&conn, "PRAGMA schema_version");
    let mut statement = conn.prepare("VACUUM").unwrap();
    control.calls.store(0, Ordering::SeqCst);
    // Interrupt at the last adjacent key comparison in the single validation pass.
    control.at.store(19, Ordering::SeqCst);
    let error = statement.run_with_row_callback(|_| Ok(())).unwrap_err();
    assert!(
        matches!(error, mako_sql::LimboError::Interrupt),
        "{error:?}"
    );
    assert_eq!(control.calls.load(Ordering::SeqCst), 19);
    drop(statement);
    control.at.store(0, Ordering::SeqCst);
    assert!(conn.get_auto_commit());
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![0]]);
    assert_eq!(integers(&conn, "PRAGMA schema_version"), schema);
    assert_eq!(
        integers(&conn, "SELECT count(*),sum(id) FROM t"),
        [vec![20, 210]]
    );
    conn.execute("PRAGMA integrity_check; VACUUM").unwrap();
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![1]]);
    assert_eq!(
        integers(&conn, "SELECT count(*) FROM t INDEXED BY i"),
        [vec![20]]
    );
}

#[test]
fn vacuum_interrupt_before_commit_discards_private_replacements() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let populated = || {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute(
            "CREATE TABLE t(id INTEGER PRIMARY KEY,v); CREATE INDEX i ON t(v);
             WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<20)
             INSERT INTO t SELECT x,x FROM n; PRAGMA auto_vacuum=1",
        )
        .unwrap();
        conn
    };
    let run = |conn: &Connection, stop| {
        let mut statement = conn.prepare("VACUUM").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let frontend = Arc::downgrade(conn.frontend());
        conn.set_progress_handler(
            1,
            Some(Box::new(move || {
                !frontend.upgrade().unwrap().get_auto_commit()
                    && counter.fetch_add(1, Ordering::SeqCst) + 1 == stop
            })),
        );
        let result = statement.run_with_row_callback(|_| Ok(()));
        conn.set_progress_handler(0, None);
        (result, calls.load(Ordering::SeqCst))
    };

    // Locate the final in-transaction poll on an identical database so that
    // changing the number of validation reads cannot move this into validation.
    let (result, last) = run(&populated(), usize::MAX);
    result.unwrap();
    assert!(last > 0);
    let conn = populated();
    let schema = integers(&conn, "PRAGMA schema_version");
    let (result, calls) = run(&conn, last);
    assert!(
        matches!(result, Err(mako_sql::LimboError::Interrupt)),
        "{result:?}"
    );
    assert_eq!(calls, last);
    assert!(conn.get_auto_commit());
    assert_eq!(integers(&conn, "PRAGMA schema_version"), schema);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![0]]);
    assert_eq!(
        integers(&conn, "SELECT count(*),sum(v) FROM t INDEXED BY i"),
        [vec![20, 210]]
    );
    conn.execute("PRAGMA integrity_check; VACUUM").unwrap();
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![1]]);
}

#[test]
fn vacuum_progress_handler_can_cancel_bulk_work_and_preserve_connection_state() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); CREATE INDEX i ON t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x,x FROM n; PRAGMA auto_vacuum=1").unwrap();
    let schema = integers(&conn, "PRAGMA schema_version");
    let mut statement = conn.prepare("VACUUM").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let callback_calls = calls.clone();
    let frontend = Arc::downgrade(conn.frontend());
    conn.set_progress_handler(
        128,
        Some(Box::new(move || {
            let connection = frontend.upgrade().unwrap();
            // SQLite permits inspection from a progress callback, but not prepare
            // or step on the same connection. These reads must not deadlock.
            assert!(!connection.get_auto_commit());
            assert_eq!(connection.total_changes(), 200);
            callback_calls.fetch_add(1, Ordering::SeqCst) + 1 == 3
        })),
    );
    let result = statement.run_with_row_callback(|_| Ok(()));
    conn.set_progress_handler(0, None);
    assert!(
        matches!(result, Err(mako_sql::LimboError::Interrupt)),
        "{result:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    drop(statement);
    assert!(conn.get_auto_commit());
    assert_eq!(conn.total_changes(), 200);
    assert_eq!(integers(&conn, "PRAGMA schema_version"), schema);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![0]]);
    assert_eq!(
        integers(&conn, "SELECT count(*),sum(v) FROM t INDEXED BY i"),
        [vec![200, 20100]]
    );
    conn.execute("PRAGMA integrity_check; VACUUM").unwrap();
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![1]]);
}

#[test]
fn vacuum_progress_handler_can_continue_without_changing_row_counters() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x FROM n").unwrap();
    let mut statement = conn.prepare("VACUUM").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let callback_calls = calls.clone();
    conn.set_progress_handler(
        128,
        Some(Box::new(move || {
            callback_calls.fetch_add(1, Ordering::SeqCst);
            false
        })),
    );
    let result = statement.run_with_row_callback(|_| Ok(()));
    conn.set_progress_handler(0, None);
    result.unwrap();
    assert!(calls.load(Ordering::SeqCst) >= 3);
    assert!(conn.get_auto_commit());
    assert_eq!(conn.total_changes(), 200);
    assert_eq!(integers(&conn, "SELECT count(*) FROM t"), [vec![200]]);
}
