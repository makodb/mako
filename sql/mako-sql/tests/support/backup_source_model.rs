use super::*;
use turso_core::backup::{Backup, BackupStep};

#[test]
fn native_source_refreshes_after_foreign_commit_and_preserves_a_held_reader() {
    let path =
        std::env::temp_dir().join(format!("mako-backup-native-source-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let io = Arc::new(turso_core::PlatformIO::new().unwrap());
    let source_db = turso_core::Database::open_file(
        io,
        path.join("source.db").to_str().unwrap(),
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap();
    let connect = || {
        source_db
            .connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap()
    };
    let source = connect();
    let writer = connect();
    source
        .execute("CREATE TABLE t(v,b); INSERT INTO t VALUES(7,zeroblob(20000)),(9,x'00')")
        .unwrap();
    let (_, db) = database();
    let destination = db.connect().unwrap();
    for held in [false, true] {
        source.execute("UPDATE t SET v=7 WHERE rowid=1").unwrap();
        let mut reader = if held {
            source.execute("BEGIN").unwrap();
            let mut reader = source.prepare("SELECT v FROM t ORDER BY rowid").unwrap();
            loop {
                match reader.step().unwrap() {
                    turso_core::StepResult::Row => break,
                    turso_core::StepResult::IO => source.db.io.step().unwrap(),
                    other => panic!("expected held source row, got {other:?}"),
                }
            }
            Some(reader)
        } else {
            None
        };
        let mut backup = Backup::new(
            destination.frontend().clone(),
            "main",
            source.clone(),
            "main",
        )
        .unwrap();
        assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
        let pages = backup.page_count();
        writer.execute("UPDATE t SET v=8 WHERE rowid=1").unwrap();
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        assert_eq!(
            backup.remaining(),
            if held {
                pages - 3
            } else {
                backup.page_count() - 1
            }
        );
        assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
        backup.finish().unwrap();
        assert_eq!(
            integers(&destination, "SELECT sum(v) FROM t"),
            [vec![if held { 16 } else { 17 }]]
        );
        if let Some(reader) = reader.as_mut() {
            reader.run_ignore_rows().unwrap();
        }
        drop(reader);
        if held {
            source.execute("COMMIT").unwrap();
        }
    }
    drop(writer);
    drop(source);
    drop(source_db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn native_empty_source_finishes_without_materializing_the_source() {
    let source_db = turso_core::Database::open_file(
        Arc::new(turso_core::MemoryIO::new()),
        ":memory:",
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap();
    let source = source_db
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    let (_, db) = database();
    let destination = db.connect().unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.clone(),
        "main",
    )
    .unwrap();
    assert!(matches!(backup.step(0).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    assert_eq!(backup.page_count(), 0);
    assert_eq!(
        integers(&destination, "SELECT count(*) FROM sqlite_schema"),
        [vec![0]]
    );
    assert!(!source.get_pager().db_initialized());
    source
        .execute("CREATE TABLE later(x); INSERT INTO later VALUES(7)")
        .unwrap();
}
