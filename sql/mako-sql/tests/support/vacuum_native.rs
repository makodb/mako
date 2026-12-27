use super::*;

#[test]
fn wal_vacuum_rebuilds_attached_catalogs_with_retained_readers_and_restart() {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend.clone(), 1, [106; 16]);
    let aux = Database::new(backend.clone(), 1, [107; 16]);
    db.initialize().unwrap();
    aux.initialize().unwrap();
    let db = db.with_catalog("aux", &aux).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA page_size=512; CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB,tag TEXT UNIQUE); INSERT INTO t VALUES(1,zeroblob(8192),'discard'),(2,zeroblob(100),'keep'); ATTACH 'aux' AS aux; CREATE TABLE aux.t(id INTEGER PRIMARY KEY,v); INSERT INTO aux.t VALUES(1,42)").unwrap();
    let reader = db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(integers(&reader, "SELECT count(*) FROM t"), [vec![2]]);
    let schema = integers(&conn, "PRAGMA schema_version")[0][0];
    conn.execute("DELETE FROM t WHERE id=1; PRAGMA aux.page_size=8192; PRAGMA main.auto_vacuum=2; VACUUM aux; VACUUM main").unwrap();
    assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![0]]);
    assert_eq!(integers(&conn, "PRAGMA page_size"), [vec![512]]);
    assert_eq!(integers(&conn, "PRAGMA aux.page_size"), [vec![4096]]);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![2]]);
    assert_eq!(integers(&conn, "PRAGMA aux.auto_vacuum"), [vec![2]]);
    assert_eq!(integers(&conn, "PRAGMA schema_version"), [vec![schema + 1]]);
    assert_eq!(integers(&reader, "SELECT count(*) FROM t"), [vec![2]]);
    reader.execute("COMMIT").unwrap();
    assert_eq!(integers(&reader, "SELECT count(*) FROM t"), [vec![1]]);
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
    drop(reader);
    drop(conn);
    drop(db);
    drop(aux);
    let backend =
        Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL connection retained backend"));
    let backend = Arc::new(backend.reopen());
    let db = Database::new(backend.clone(), 1, [106; 16]);
    let aux = Database::new(backend, 1, [107; 16]);
    db.initialize().unwrap();
    aux.initialize().unwrap();
    let conn = db.connect().unwrap();
    let other = aux.connect().unwrap();
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t WHERE tag='keep'"),
        [vec![2, 100]]
    );
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![2]]);
    assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![0]]);
    assert_eq!(integers(&other, "PRAGMA auto_vacuum"), [vec![2]]);
    assert_eq!(integers(&other, "SELECT v FROM t"), [vec![42]]);
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
    assert_eq!(query(&other, "PRAGMA integrity_check"), [vec![json!("ok")]]);
}

#[test]
fn rollback_vacuum_applies_page_geometry_and_mode_across_restart() {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend.clone(), 1, [108; 16]);
    db.initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v BLOB); INSERT INTO t VALUES(1,zeroblob(20000)); PRAGMA max_page_count=1").unwrap();
    let before = integers(&conn, "PRAGMA max_page_count")[0][0];
    conn.execute("PRAGMA page_size=512; PRAGMA auto_vacuum=1; VACUUM")
        .unwrap();
    assert_eq!(integers(&conn, "PRAGMA page_size"), [vec![512]]);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![1]]);
    assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![0]]);
    let pages = integers(&conn, "PRAGMA page_count")[0][0];
    assert!(pages > before);
    assert_eq!(integers(&conn, "PRAGMA max_page_count"), [vec![pages]]);
    conn.execute("PRAGMA auto_vacuum=0; VACUUM").unwrap();
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![0]]);
    drop(conn);
    drop(db);
    let backend =
        Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL connection retained backend"));
    let db = Database::new(Arc::new(backend.reopen()), 1, [108; 16]);
    db.initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(integers(&conn, "PRAGMA page_size"), [vec![512]]);
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![0]]);
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t"),
        [vec![1, 20000]]
    );
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
}

struct VacuumFailure {
    connection: std::sync::Weak<turso_core::Connection>,
    interrupt: std::sync::atomic::AtomicBool,
}
unsafe fn fail_vacuum_comparison(
    context: usize,
    left: &[u8],
    right: &[u8],
) -> turso_core::Result<std::cmp::Ordering> {
    let failure = unsafe { &*(context as *const VacuumFailure) };
    if failure.interrupt.load(std::sync::atomic::Ordering::SeqCst) {
        failure.connection.upgrade().unwrap().interrupt();
    }
    Ok(left.cmp(right))
}
unsafe extern "C" fn drop_vacuum_failure(context: usize) {
    drop(unsafe { Arc::from_raw(context as *const VacuumFailure) });
}

#[test]
fn wal_vacuum_consumes_page_request_after_rebuild_interrupt_but_not_transaction_rejection() {
    check_failed_wal_vacuum(&["transaction", "interrupt"]);
}

#[test]
fn wal_vacuum_consumes_page_request_after_query_only_but_not_active_statement_rejection() {
    check_failed_wal_vacuum(&["active", "query_only"]);
}

fn check_failed_wal_vacuum(failures: &[&str]) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let backend = Arc::new(support::Cluster::new_sql());
    for (index, failure) in failures.iter().enumerate() {
        let db = Database::new(backend.clone(), 1, [110 + index as u8; 16]);
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        let control = Arc::new(VacuumFailure {
            connection: Arc::downgrade(conn.frontend()),
            interrupt: AtomicBool::new(false),
        });
        conn.register_fallible_collation(
            "vacuum_order".into(),
            Arc::into_raw(control.clone()) as usize,
            fail_vacuum_comparison,
            Some(drop_vacuum_failure),
        );
        conn.execute("CREATE TABLE t(v TEXT); CREATE INDEX i ON t(v COLLATE vacuum_order); WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<20) INSERT INTO t SELECT printf('%02d',x) FROM n; PRAGMA page_size=512").unwrap();
        let schema = integers(&conn, "PRAGMA schema_version");
        let mut active = None;
        match *failure {
            "transaction" => conn.execute("BEGIN").unwrap(),
            "query_only" => conn.execute("PRAGMA query_only=1").unwrap(),
            "active" => {
                let mut reader = conn.prepare("SELECT * FROM t").unwrap();
                assert!(matches!(reader.step().unwrap(), mako_sql::StepResult::Row));
                active = Some(reader);
            }
            "interrupt" => control.interrupt.store(true, Ordering::SeqCst),
            _ => unreachable!(),
        }
        let error = conn.execute("VACUUM").unwrap_err();
        assert_eq!(
            error.sqlite_result_code(),
            match *failure {
                "interrupt" => 9,
                "query_only" => 8,
                _ => 1,
            }
        );
        control.interrupt.store(false, Ordering::SeqCst);
        if *failure == "transaction" {
            conn.execute("ROLLBACK").unwrap();
        }
        if *failure == "query_only" {
            conn.execute("PRAGMA query_only=0").unwrap();
        }
        if let Some(mut reader) = active {
            reader.reset().unwrap();
        }
        assert!(conn.get_auto_commit());
        assert_eq!(integers(&conn, "PRAGMA schema_version"), schema);
        assert_eq!(integers(&conn, "SELECT count(*) FROM t"), [vec![20]]);
        conn.execute("PRAGMA journal_mode=DELETE; VACUUM").unwrap();
        let expected = if matches!(*failure, "interrupt" | "query_only") {
            4096
        } else {
            512
        };
        assert_eq!(
            integers(&conn, "PRAGMA page_size"),
            [vec![expected]],
            "{failure}"
        );
        assert_eq!(
            integers(&conn, "SELECT count(*) FROM t INDEXED BY i"),
            [vec![20]]
        );
        assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
    }
}
