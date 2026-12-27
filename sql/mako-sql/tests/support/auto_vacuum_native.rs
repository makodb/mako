use super::*;

#[test]
fn none_survives_restart() {
    restart(0);
}

#[test]
fn full_survives_restart() {
    restart(1);
}

#[test]
fn incremental_survives_restart() {
    restart(2);
}

fn restart(mode: i64) {
    let backend = Arc::new(support::Cluster::new_sql());
    let db = Database::new(backend.clone(), 1, [105; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute(format!("PRAGMA page_size=512; PRAGMA auto_vacuum={mode}; CREATE TABLE t(id INTEGER PRIMARY KEY, v BLOB, tag TEXT UNIQUE); INSERT INTO t VALUES(1,zeroblob(8192),'discard'),(2,zeroblob(100),'keep')")).unwrap();
    conn.execute("BEGIN; DELETE FROM t WHERE id=1; SAVEPOINT s")
        .unwrap();
    let free = integers(&conn, "PRAGMA freelist_count")[0][0];
    assert!(free > 2);
    let steps = integers(&conn, "PRAGMA incremental_vacuum(2)");
    assert_eq!(steps.len(), if mode == 0 { 0 } else { 2 });
    assert!(steps.iter().all(Vec::is_empty));
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![free]]);
    conn.execute("COMMIT").unwrap();
    if mode == 2 {
        let mut stmt = conn.prepare("PRAGMA incremental_vacuum(3)").unwrap();
        assert!(matches!(stmt.step().unwrap(), mako_sql::StepResult::Row));
        stmt.reset().unwrap();
    }
    let expected_free = match mode {
        1 => 0,
        2 => free - 1,
        _ => free,
    };
    assert_eq!(
        integers(&conn, "PRAGMA freelist_count"),
        [vec![expected_free]]
    );
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
    drop(conn);
    drop(db);
    let backend =
        Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("SQL connection retained backend"));
    let backend = Arc::new(backend.reopen());
    let db = Database::new(backend, 1, [105; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(integers(&conn, "PRAGMA auto_vacuum"), [vec![mode]]);
    assert_eq!(integers(&conn, "PRAGMA page_size"), [vec![512]]);
    assert_eq!(
        integers(&conn, "PRAGMA freelist_count"),
        [vec![expected_free]]
    );
    assert_eq!(
        integers(&conn, "SELECT id,length(v) FROM t WHERE tag='keep'"),
        [vec![2, 100]]
    );
    assert_eq!(query(&conn, "PRAGMA integrity_check"), [vec![json!("ok")]]);
}
