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
