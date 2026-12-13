use super::*;
use turso_core::backup::{Backup, BackupStep};

fn native_integer(connection: &Arc<turso_core::Connection>, sql: &str) -> i64 {
    let mut value = None;
    connection
        .prepare(sql)
        .unwrap()
        .run_with_row_callback(|row| {
            if let Value::Numeric(Numeric::Integer(integer)) = row.get_value(0) {
                value = Some(*integer);
            } else {
                panic!("expected integer from {sql}");
            }
            Ok(())
        })
        .unwrap();
    value.expect("one row")
}

fn assert_same_backup_image(mut source: Vec<u8>, mut destination: Vec<u8>) {
    assert_eq!(source.len(), destination.len());
    // Backup preserves destination journal policy and advances its schema
    // cookie. Commit can also change the file counter and writer version.
    for range in [18..20, 24..28, 40..44, 92..100] {
        source[range.clone()].fill(0);
        destination[range].fill(0);
    }
    assert!(source == destination, "backup changed native page contents");
}

#[test]
fn backup_native_pages_preserve_free_pages_and_record_layout() {
    let directory =
        std::env::temp_dir().join(format!("mako-backup-native-pages-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let oracle = std::env::var_os("MAKO_SQLITE_ORACLE").expect("pinned SQLite oracle");
    for vacuum in [0, 2] {
        let source_path = directory.join(format!("source-{vacuum}.db"));
        let destination_path = directory.join(format!("destination-{vacuum}.db"));
        for (path, sql) in [
            (&source_path, format!("PRAGMA page_size=1024; PRAGMA auto_vacuum={vacuum}; CREATE TABLE t(v INTEGER PRIMARY KEY,b); WITH RECURSIVE n(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<200) INSERT INTO t SELECT x,zeroblob(800) FROM n; CREATE INDEX by_v ON t(v DESC); CREATE TABLE discard(x); INSERT INTO discard VALUES(zeroblob(90000)); DROP TABLE discard; DELETE FROM t WHERE v%3=0; PRAGMA user_version=123;")),
            (&destination_path, "PRAGMA page_size=1024; CREATE TABLE old(x,b); INSERT INTO old VALUES(99,zeroblob(400000)); PRAGMA schema_version=99;".to_owned()),
        ] {
            let output = std::process::Command::new(&oracle).args(["-cmd", ".dbconfig defensive off"]).arg(path).arg(sql).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        }
        let open = |path: &std::path::Path| {
            turso_core::Database::open_file_with_flags(
                Arc::new(turso_core::PlatformIO::new().unwrap()),
                path.to_str().unwrap(),
                turso_core::OpenFlags::default(),
                turso_core::DatabaseOpts::new().with_autovacuum(true),
                None,
                Arc::new(turso_sqlite::SqliteDialect),
            )
            .unwrap()
        };
        let source_db = open(&source_path);
        let destination_db = open(&destination_path);
        let source = source_db
            .connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap();
        let destination = destination_db
            .connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap();
        source.execute("PRAGMA journal_mode=WAL").unwrap();
        destination.execute("PRAGMA journal_mode=WAL").unwrap();
        let pages = native_integer(&source, "PRAGMA page_count") as u32;
        let free = native_integer(&source, "PRAGMA freelist_count");
        assert!(free > 0);
        let before = source.serialize("main").unwrap();
        let old_destination = destination.serialize("main").unwrap();
        let start = || Backup::new(destination.clone(), "main", source.clone(), "main").unwrap();
        let mut backup = start();
        assert!(matches!(backup.step(3).unwrap(), BackupStep::More));
        backup.finish().unwrap();
        drop(backup);
        assert_eq!(
            native_integer(&destination, "SELECT length(b) FROM old"),
            400000
        );
        assert_eq!(destination.serialize("main").unwrap(), old_destination);
        let mut backup = start();
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        assert_eq!(
            (backup.remaining(), backup.page_count()),
            (pages - 1, pages)
        );
        assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
        assert_eq!(backup.remaining(), pages - 3);
        assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
        backup.finish().unwrap();
        drop(backup);
        assert_eq!(
            native_integer(&destination, "PRAGMA page_count"),
            i64::from(pages)
        );
        assert_eq!(native_integer(&destination, "PRAGMA freelist_count"), free);
        assert_eq!(native_integer(&destination, "PRAGMA schema_version"), 100);
        assert_eq!(
            native_integer(&destination, "SELECT count(*) FROM t INDEXED BY by_v"),
            134
        );
        assert_same_backup_image(before, destination.serialize("main").unwrap());
        let writer = source_db
            .connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap();
        for held in [false, true] {
            writer
                .execute("UPDATE t SET b=zeroblob(800) WHERE v=1")
                .unwrap();
            if held {
                source.execute("BEGIN; SELECT count(*) FROM t").unwrap();
            }
            let pages = native_integer(&source, "PRAGMA page_count") as u32;
            let mut backup = start();
            assert!(matches!(backup.step(3).unwrap(), BackupStep::More));
            writer
                .execute("UPDATE t SET b=zeroblob(900) WHERE v=1")
                .unwrap();
            assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
            let expected_remaining = if held {
                pages - 4
            } else {
                native_integer(&source, "PRAGMA page_count") as u32 - 1
            };
            assert_eq!(backup.remaining(), expected_remaining);
            let expected = source.serialize("main").unwrap();
            assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
            backup.finish().unwrap();
            drop(backup);
            assert_eq!(
                native_integer(&destination, "SELECT length(b) FROM t WHERE v=1"),
                if held { 800 } else { 900 }
            );
            assert_same_backup_image(expected, destination.serialize("main").unwrap());
            if held {
                source.execute("COMMIT").unwrap();
            }
        }
        drop(writer);
        destination
            .execute("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        drop(destination);
        drop(source);
        drop(destination_db);
        drop(source_db);
        let output = std::process::Command::new(&oracle)
            .arg(&destination_path)
            .arg("PRAGMA integrity_check; SELECT count(*) FROM t; PRAGMA user_version;")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "ok\n134\n123\n");
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn backup_native_destination_survives_reopen_and_matches_sqlite_integrity() {
    let directory = std::env::temp_dir().join(format!(
        "mako-backup-native-destination-{}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    let oracle = std::env::var_os("MAKO_SQLITE_ORACLE").expect("pinned SQLite oracle");
    for vacuum in 0..=2 {
        let (_, source_db) = database();
        let source = source_db.connect().unwrap();
        source.execute(format!("PRAGMA auto_vacuum={vacuum}; CREATE TABLE t(v INTEGER UNIQUE,b); INSERT INTO t(rowid,v,b) VALUES(-7,42,zeroblob(20000)),(1007,9,x'00ff'); CREATE TABLE wr(k TEXT PRIMARY KEY,v) WITHOUT ROWID; INSERT INTO wr VALUES('key',77); PRAGMA user_version=123")).unwrap();
        let path = directory.join(format!("destination-{vacuum}.db"));
        let setup = std::process::Command::new(&oracle).args(["-cmd", ".dbconfig defensive off"]).arg(&path)
            .arg("CREATE TABLE old(x,b); INSERT INTO old VALUES(99,zeroblob(200000)); PRAGMA schema_version=99;")
            .output().unwrap();
        assert!(
            setup.status.success(),
            "{}",
            String::from_utf8_lossy(&setup.stderr)
        );
        let open = || {
            turso_core::Database::open_file(
                Arc::new(turso_core::PlatformIO::new().unwrap()),
                path.to_str().unwrap(),
                Arc::new(turso_sqlite::SqliteDialect),
            )
            .unwrap()
        };
        let db = open();
        let connect = || {
            db.connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap()
        };
        let destination = connect();
        let observer = connect();
        assert_eq!(native_integer(&destination, "PRAGMA schema_version"), 99);
        assert_eq!(native_integer(&observer, "SELECT x FROM old"), 99);
        let mut backup = Backup::new(
            destination.clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap();
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        backup.finish().unwrap();
        drop(backup);
        assert_eq!(
            native_integer(&destination, "SELECT length(b) FROM old"),
            200000
        );
        let mut backup = Backup::new(
            destination.clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap();
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        source.execute("UPDATE t SET v=43 WHERE rowid=-7").unwrap();
        assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
        backup.finish().unwrap();
        drop(backup);
        assert_eq!(native_integer(&destination, "SELECT sum(v) FROM t"), 52);
        assert_eq!(native_integer(&observer, "SELECT v FROM wr"), 77);
        assert_eq!(native_integer(&destination, "PRAGMA schema_version"), 100);
        assert_eq!(native_integer(&destination, "PRAGMA auto_vacuum"), vacuum);
        destination
            .execute("CREATE TABLE later(x); INSERT INTO later VALUES(zeroblob(3500000))")
            .unwrap();
        destination.execute("BEGIN; INSERT INTO later VALUES(zeroblob(90000)); SAVEPOINT s; DELETE FROM t WHERE rowid=-7; ROLLBACK TO s; RELEASE s; COMMIT; BEGIN; CREATE TABLE undone(x); INSERT INTO undone VALUES(zeroblob(20000)); ROLLBACK;").unwrap();
        drop(observer);
        drop(destination);
        drop(db);
        let db = open();
        let reopened = db
            .connect(turso_core::ConnectOpts::new(
                turso_core::SessionRole::Superuser,
            ))
            .unwrap();
        assert_eq!(native_integer(&reopened, "SELECT sum(v) FROM t"), 52);
        assert_eq!(
            native_integer(&reopened, "SELECT max(length(x)) FROM later"),
            3500000
        );
        reopened.execute("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(reopened);
        drop(db);
        let oracle = std::env::var_os("MAKO_SQLITE_ORACLE").expect("pinned SQLite oracle");
        let output = std::process::Command::new(oracle).arg(&path)
            .arg("PRAGMA integrity_check; SELECT sum(v) FROM t; SELECT v FROM wr; PRAGMA user_version;")
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "ok\n52\n77\n123\n"
        );
    }
    std::fs::remove_dir_all(directory).unwrap();
}
