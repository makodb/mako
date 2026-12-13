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
