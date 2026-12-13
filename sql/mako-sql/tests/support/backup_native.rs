use super::*;
use turso_core::backup::{Backup, BackupStep};

#[test]
fn incremental_backup_restarts_preserves_allocation_and_survives_reopen() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [121; 16]);
    let destination_db = Database::new(backend.clone(), 1, [122; 16]);
    source_db.initialize().unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t VALUES(42,zeroblob(10000)),(9,zeroblob(20000)); DELETE FROM t WHERE v=9").unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99); PRAGMA schema_version=99")
        .unwrap();
    let pages = integers(&source, "PRAGMA page_count")[0][0] as u32;
    let free = integers(&source, "PRAGMA freelist_count")[0][0];
    assert!(pages > 2 && free > 0);
    let start = || {
        Backup::new(
            destination.frontend().clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap()
    };
    let mut cancelled = start();
    assert!(matches!(cancelled.step(1).unwrap(), BackupStep::More));
    cancelled.finish().unwrap();
    drop(cancelled);
    assert_eq!(integers(&destination, "SELECT x FROM old"), [vec![99]]);
    let writer = destination_db.connect().unwrap();
    writer.execute("INSERT INTO old VALUES(7)").unwrap();
    let observer = destination_db.connect().unwrap();
    let mut backup = start();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 1);
    assert_eq!(integers(&observer, "SELECT sum(x) FROM old"), [vec![106]]);
    assert!(matches!(
        writer.execute("INSERT INTO old VALUES(1)"),
        Err(turso_core::LimboError::Busy)
    ));
    let source_writer = source_db.connect().unwrap();
    source_writer.execute("UPDATE t SET v=43").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 1);
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(
        integers(&observer, "SELECT v,length(b) FROM t"),
        [vec![43, 10000]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA page_count"),
        [vec![i64::from(pages)]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA freelist_count"),
        [vec![free]]
    );
    assert_eq!(
        query(&destination, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
    drop(source_writer);
    drop(writer);
    drop(observer);
    drop(source);
    drop(destination);
    drop(source_db);
    drop(destination_db);
    let backend = Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("backup retained backend"));
    let destination_db = Database::new(Arc::new(backend.reopen()), 1, [122; 16]);
    let destination = destination_db.connect().unwrap();
    assert_eq!(
        integers(&destination, "SELECT v,length(b) FROM t"),
        [vec![43, 10000]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA freelist_count"),
        [vec![free]]
    );
    assert_eq!(integers(&destination, "PRAGMA schema_version"), [vec![100]]);
}

#[test]
fn rollback_backup_waits_for_destination_readers_and_releases_exclusion_on_cancel() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [123; 16]);
    let destination_db = Database::new(backend, 1, [124; 16]);
    source_db.initialize().unwrap();
    destination_db
        .initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source
        .execute("CREATE TABLE t(v,b); INSERT INTO t VALUES(42,zeroblob(10000))")
        .unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let reader = destination_db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.frontend().clone(),
        "main",
    )
    .unwrap();
    assert!(matches!(backup.step(1), Err(turso_core::LimboError::Busy)));
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    reader.execute("COMMIT").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    backup.finish().unwrap();
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    reader.execute("INSERT INTO old VALUES(7)").unwrap();
}
