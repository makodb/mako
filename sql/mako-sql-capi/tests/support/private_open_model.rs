use super::*;

const RW: i32 = sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE;
const URI: i32 = RW | sqlite::SQLITE_OPEN_URI;

#[test]
fn private_open_never_bypasses_mako_for_persistent_attachments() {
    let directory =
        std::env::temp_dir().join(format!("mako-private-attachments-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    for (index, name) in [c"", c":memory:"].into_iter().enumerate() {
        let path = directory.join(format!("must-not-create-{index}.db"));
        let db = open(name, RW);
        assert_eq!(
            exec(db, &format!("ATTACH '{}' AS blocked", path.display())),
            sqlite::SQLITE_ERROR
        );
        assert!(!path.exists());
        execute(db, "ATTACH ':memory:' AS scratch; CREATE TABLE scratch.t(x); INSERT INTO scratch.t VALUES(7)");
        assert_eq!(scalar(db, c"SELECT x FROM scratch.t"), 7);
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn private_open_temporary_names_and_files_follow_statement_lifetime() {
    let files = || {
        let prefix = format!("turso-temp-{}-", std::process::id());
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&prefix)
                    && path.extension().is_some_and(|extension| extension == "db")
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    let db = open(c"", RW);
    let paths = files().difference(&before).cloned().collect::<Vec<_>>();
    assert_eq!(paths.len(), 1);
    let description = prepare(db, c"PRAGMA database_list");
    unsafe {
        assert_eq!(sqlite::sqlite3_step(description), sqlite::SQLITE_ROW);
        assert_eq!(
            CStr::from_ptr(sqlite::sqlite3_column_text(description, 2).cast()),
            c""
        );
        assert_eq!(sqlite::sqlite3_finalize(description), sqlite::SQLITE_OK);
        let statement = prepare(db, c"SELECT 42");
        assert_eq!(sqlite::sqlite3_close_v2(db), sqlite::SQLITE_OK);
        assert!(paths[0].exists());
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
    assert!(!paths[0].exists());
    for suffix in ["-wal", "-shm"] {
        assert!(!std::path::Path::new(&format!("{}{suffix}", paths[0].display())).exists());
    }
}

#[test]
fn private_open_without_registration_preserves_access_and_isolation() {
    // This case also runs by itself, before any Mako provider is installed.
    for (name, flags, readonly) in [
        (c":memory:", RW, false),
        (c":memory:", sqlite::SQLITE_OPEN_READONLY, true),
        (c"", RW, false),
        (c"", sqlite::SQLITE_OPEN_READONLY, true),
        (c"unused-name", RW | sqlite::SQLITE_OPEN_MEMORY, false),
        (
            c"unused-name",
            sqlite::SQLITE_OPEN_READONLY | sqlite::SQLITE_OPEN_MEMORY,
            true,
        ),
        (
            c"file:private?mode=memory",
            sqlite::SQLITE_OPEN_URI | sqlite::SQLITE_OPEN_READONLY,
            false,
        ),
        (c"file::memory:?mode=ro", URI, true),
        (c"file:private?mo%64e=mem%6fry#mode=invalid", URI, false),
    ] {
        let db = open(name, flags);
        assert_eq!(
            unsafe { sqlite::sqlite3_db_readonly(db, c"main".as_ptr()) },
            i32::from(readonly)
        );
        assert_eq!(
            unsafe { CStr::from_ptr(sqlite::sqlite3_db_filename(db, c"main".as_ptr())) },
            c""
        );
        assert_eq!(
            exec(db, "CREATE TABLE t(x)"),
            if readonly {
                sqlite::SQLITE_READONLY
            } else {
                sqlite::SQLITE_OK
            }
        );
        execute(
            db,
            "CREATE TEMP TABLE scratch(x); INSERT INTO scratch VALUES(7)",
        );
        let other = open(name, flags);
        assert_eq!(exec(other, "SELECT * FROM t"), sqlite::SQLITE_ERROR);
        assert!(mako_sql_capi::storage_error(unsafe { &*db }).is_none());
        unsafe {
            assert_eq!(sqlite::sqlite3_close(other), sqlite::SQLITE_OK);
            assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
        }
    }
    let mut db = std::ptr::null_mut();
    assert_eq!(
        unsafe { sqlite::sqlite3_open(std::ptr::null(), &mut db) },
        sqlite::SQLITE_OK
    );
    execute(db, "CREATE TABLE t(x)");
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

#[test]
fn private_open_uri_resolves_registered_catalog_and_enforces_modes() {
    let (_, database) = database();
    let _registration = register(c"model uri ?#%", database).unwrap();
    let writer = open(c"model uri ?#%", RW | sqlite::SQLITE_OPEN_URI);
    execute(writer, "CREATE TABLE t(x); INSERT INTO t VALUES(42)");
    let reader = open(c"file:model%20uri%20%3f%23%25?mode=ro#ignored", URI);
    assert_eq!(scalar(reader, c"SELECT x FROM t"), 42);
    assert_eq!(exec(reader, "UPDATE t SET x=7"), sqlite::SQLITE_READONLY);
    assert_eq!(
        unsafe { sqlite::sqlite3_db_readonly(reader, c"main".as_ptr()) },
        1
    );
    assert_eq!(
        unsafe { CStr::from_ptr(sqlite::sqlite3_db_filename(reader, c"main".as_ptr())) },
        c"model uri ?#%"
    );
    for (name, flags, expected, message) in [
        (
            c"file:model?mode=invalid",
            URI,
            sqlite::SQLITE_ERROR,
            "no such access mode: invalid",
        ),
        (
            c"file:model?cache=invalid",
            URI,
            sqlite::SQLITE_ERROR,
            "no such cache mode: invalid",
        ),
        (
            c"file:model?mode=rw",
            sqlite::SQLITE_OPEN_URI | sqlite::SQLITE_OPEN_READONLY,
            sqlite::SQLITE_PERM,
            "access mode not allowed: rw",
        ),
        (
            c"file:model?mode=rwc",
            sqlite::SQLITE_OPEN_URI | sqlite::SQLITE_OPEN_READWRITE,
            sqlite::SQLITE_PERM,
            "access mode not allowed: rwc",
        ),
        (
            c"file://remote/db?mode=memory",
            URI,
            sqlite::SQLITE_ERROR,
            "invalid uri authority: remote",
        ),
        (
            c"file::memory:?vfs=missing-vfs",
            URI,
            sqlite::SQLITE_ERROR,
            "no such vfs: missing-vfs",
        ),
    ] {
        let mut db = std::ptr::null_mut();
        assert_eq!(
            unsafe { sqlite::sqlite3_open_v2(name.as_ptr(), &mut db, flags, std::ptr::null()) },
            expected
        );
        assert!(!db.is_null());
        assert_eq!(
            unsafe { CStr::from_ptr(sqlite::sqlite3_errmsg(db)) }
                .to_str()
                .unwrap(),
            message
        );
        assert_eq!(mako_sql_capi::last_open_failure().unwrap().code, expected);
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
    let private = open(c":memory:", RW);
    assert!(mako_sql_capi::last_open_failure().is_none());
    unsafe {
        assert_eq!(sqlite::sqlite3_close(private), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(reader), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(writer), sqlite::SQLITE_OK);
    }
}

#[test]
fn private_open_shared_memory_lives_until_the_last_statement_closes() {
    let name = c"file::memory:?cache=shared";
    let writer = open(name, URI);
    execute(writer, "CREATE TABLE t(x); INSERT INTO t VALUES(42)");
    let reader = open(c"file::memory:?cache=shared&mode=ro", URI);
    assert_eq!(scalar(reader, c"SELECT x FROM t"), 42);
    assert_eq!(exec(reader, "UPDATE t SET x=7"), sqlite::SQLITE_READONLY);
    let private = open(c"file::memory:?cache=private", URI);
    assert_eq!(exec(private, "SELECT * FROM t"), sqlite::SQLITE_ERROR);
    let statement = prepare(writer, c"SELECT x FROM t");
    unsafe {
        assert_eq!(sqlite::sqlite3_close_v2(writer), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(reader), sqlite::SQLITE_OK);
        let late = open(name, URI);
        assert_eq!(scalar(late, c"SELECT x FROM t"), 42);
        assert_eq!(sqlite::sqlite3_close(late), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(private), sqlite::SQLITE_OK);
        let fresh = open(name, URI);
        assert_eq!(exec(fresh, "SELECT * FROM t"), sqlite::SQLITE_ERROR);
        assert_eq!(sqlite::sqlite3_close(fresh), sqlite::SQLITE_OK);
    }
}

#[test]
fn private_open_backup_roundtrip_keeps_mako_catalog_identity() {
    let (_, database) = database();
    let _registration = register(c"model-private-backup", database).unwrap();
    let mako = open(c"model-private-backup", RW);
    execute(
        mako,
        "CREATE TABLE t(x UNIQUE,b); INSERT INTO t VALUES(42,zeroblob(20000))",
    );
    let memory = open(c":memory:", RW);
    for (source, destination) in [(mako, memory), (memory, mako)] {
        unsafe {
            let backup = sqlite::sqlite3_backup_init(
                destination,
                c"main".as_ptr(),
                source,
                c"main".as_ptr(),
            );
            assert!(!backup.is_null());
            assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
            assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
        }
        assert_eq!(
            scalar(destination, c"SELECT x FROM t"),
            if source == mako { 42 } else { 7 }
        );
        if destination == memory {
            execute(memory, "UPDATE t SET x=7");
        }
    }
    unsafe {
        assert_eq!(sqlite::sqlite3_close(memory), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(mako), sqlite::SQLITE_OK);
        let reopened = open(c"model-private-backup", RW);
        assert_eq!(scalar(reopened, c"SELECT x FROM t"), 7);
        assert_eq!(scalar(reopened, c"SELECT length(b) FROM t"), 20000);
        assert_eq!(sqlite::sqlite3_close(reopened), sqlite::SQLITE_OK);
    }
}
