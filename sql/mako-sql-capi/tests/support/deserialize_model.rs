use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    // Call the public SQLite ABI independently of Turso's Rust declaration.
    #[link_name = "sqlite3_deserialize"]
    fn deserialize_api(
        db: *mut std::ffi::c_void,
        schema: *const std::ffi::c_char,
        data: *mut u8,
        size: i64,
        capacity: i64,
        flags: u32,
    ) -> i32;

    #[link_name = "sqlite3_create_function_v2"]
    fn create_function_api(
        db: *mut std::ffi::c_void,
        name: *const std::ffi::c_char,
        arguments: i32,
        flags: i32,
        context: *mut std::ffi::c_void,
        scalar: Option<
            unsafe extern "C" fn(*mut std::ffi::c_void, i32, *mut *mut std::ffi::c_void),
        >,
        step: Option<unsafe extern "C" fn()>,
        finalizer: Option<unsafe extern "C" fn()>,
        destroy: Option<unsafe extern "C" fn(*mut std::ffi::c_void)>,
    ) -> i32;
}

fn sqlite_image() -> Vec<u8> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "mako-deserialize-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("source.db");
    let binary = std::env::var_os("MAKO_SQLITE_ORACLE")
        .expect("deserialization requires the pinned SQLite oracle");
    let result = std::process::Command::new(binary)
        .arg(&path)
        .arg("PRAGMA page_size=1024; CREATE TABLE t(x); INSERT INTO t VALUES(7); CREATE INDEX by_x ON t(x); PRAGMA user_version=123")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    std::fs::remove_dir_all(directory).unwrap();
    bytes
}

fn replace(
    db: *mut sqlite::sqlite3,
    schema: Option<&CStr>,
    image: &mut [u8],
    size: usize,
    flags: u32,
) -> i32 {
    unsafe {
        deserialize_api(
            db.cast(),
            schema.map_or(std::ptr::null(), CStr::as_ptr),
            image.as_mut_ptr(),
            size as i64,
            image.len() as i64,
            flags,
        )
    }
}

#[test]
fn deserialize_main_preserves_connection_state_and_shared_catalog() {
    unsafe extern "C" fn identity(
        context: *mut std::ffi::c_void,
        _: i32,
        values: *mut *mut std::ffi::c_void,
    ) {
        unsafe { sqlite::sqlite3_result_int64(context, sqlite::sqlite3_value_int64(*values)) };
    }
    let (_, database) = database();
    let _registration = register(c"model-deserialize-main", database).unwrap();
    let db = open(c"model-deserialize-main", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, "CREATE TABLE t(x); INSERT INTO t VALUES(99); CREATE TEMP TABLE tt(x); INSERT INTO tt VALUES(77); ATTACH ':memory:' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(88); PRAGMA foreign_keys=ON");
    let peer = open(c"model-deserialize-main", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(
        unsafe {
            create_function_api(
                db.cast(),
                c"identity".as_ptr(),
                1,
                1,
                std::ptr::null_mut(),
                Some(identity),
                None,
                None,
                None,
            )
        },
        sqlite::SQLITE_OK
    );
    let statement = prepare(db, c"SELECT identity(x)+?1 FROM t");
    assert_eq!(
        unsafe { sqlite::sqlite3_bind_int(statement, 1, 5) },
        sqlite::SQLITE_OK
    );
    let changes = unsafe { sqlite::sqlite3_total_changes64(db) };
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    assert_eq!(unsafe { sqlite::sqlite3_total_changes64(db) }, changes);
    assert_eq!(scalar(db, c"PRAGMA foreign_keys"), 1);
    assert_eq!(scalar(db, c"SELECT x FROM tt"), 77);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 88);
    assert_eq!(scalar(db, c"PRAGMA user_version"), 123);
    unsafe {
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(statement, 0), 12);
        assert_eq!(sqlite::sqlite3_reset(statement), sqlite::SQLITE_OK);
        assert_eq!(
            CStr::from_ptr(sqlite::sqlite3_db_filename(db, c"main".as_ptr())),
            c""
        );
    }
    execute(db, "UPDATE t SET x=8");
    assert_eq!(scalar(peer, c"SELECT x FROM t"), 99);
    execute(peer, "UPDATE t SET x=100");
    assert_eq!(scalar(db, c"SELECT x FROM t"), 8);
    unsafe {
        assert_eq!(sqlite::sqlite3_close(peer), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close_v2(db), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(statement, 0), 13);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
}

#[test]
fn deserialize_borrowed_buffer_enforces_capacity_and_readonly() {
    for flags in [0, 4] {
        let db = open(
            c":memory:",
            sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
        );
        let mut image = sqlite_image();
        let size = image.len();
        let pointer = image.as_mut_ptr();
        assert_eq!(
            replace(db, Some(c"MaIn"), &mut image, size, flags),
            sqlite::SQLITE_OK
        );
        // SQLite's READONLY deserialization flag blocks writes without changing
        // sqlite3_db_readonly, which reports the database's open mode.
        assert_eq!(
            unsafe { sqlite::sqlite3_db_readonly(db, c"main".as_ptr()) },
            0
        );
        let mut length = -1;
        let actual = unsafe { sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut length, 1) };
        assert_eq!(actual, pointer);
        assert_eq!(length, size as i64);
        assert_eq!(
            exec(db, "UPDATE t SET x=8"),
            if flags == 4 {
                sqlite::SQLITE_READONLY
            } else {
                sqlite::SQLITE_OK
            }
        );
        assert_eq!(
            exec(db, "INSERT INTO t VALUES(zeroblob(20000))"),
            if flags == 4 {
                sqlite::SQLITE_READONLY
            } else {
                sqlite::SQLITE_FULL
            }
        );
        assert_eq!(scalar(db, c"SELECT count(*) FROM t"), 1);
        assert_eq!(
            scalar(db, c"SELECT x FROM t"),
            if flags == 4 { 7 } else { 8 }
        );
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
        // Borrowed storage is still owned by this Vec after close.
        serialization::check_sqlite(
            &image,
            "SELECT x FROM t INDEXED BY by_x; PRAGMA integrity_check",
            if flags == 4 { "7\nok" } else { "8\nok" },
        );
    }
}

#[test]
fn deserialize_attached_image_leaves_main_and_temp_unchanged() {
    let (_, database) = database();
    let _registration = register(c"model-deserialize-attached", database).unwrap();
    let db = open(c"model-deserialize-attached", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, "CREATE TABLE t(x); INSERT INTO t VALUES(99); CREATE TEMP TABLE tt(x); INSERT INTO tt VALUES(77); ATTACH ':memory:' AS aux; CREATE TABLE aux.old(x)");
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(
        replace(db, Some(c"aux"), &mut image, size, 0),
        sqlite::SQLITE_OK
    );
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 7);
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 99);
    assert_eq!(scalar(db, c"SELECT x FROM tt"), 77);
    execute(
        db,
        "BEGIN; UPDATE aux.t SET x=8; UPDATE main.t SET x=100; ROLLBACK",
    );
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 7);
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 99);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

#[test]
fn deserialize_invalid_schema_preserves_catalog_and_error_state() {
    let (_, database) = database();
    let _registration = register(c"model-deserialize-invalid", database).unwrap();
    let db = open(c"model-deserialize-invalid", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        db,
        "CREATE TABLE t(x); INSERT INTO t VALUES(99); CREATE TEMP TABLE tt(x)",
    );
    for schema in [c"temp", c"missing"] {
        let mut image = sqlite_image();
        let size = image.len();
        assert_eq!(
            replace(db, Some(schema), &mut image, size, 0),
            sqlite::SQLITE_ERROR
        );
        assert_eq!(unsafe { sqlite::sqlite3_errcode(db) }, sqlite::SQLITE_OK);
        assert_eq!(scalar(db, c"SELECT x FROM t"), 99);
    }
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

#[test]
fn deserialize_owned_image_grows_and_survives_zombie_close() {
    let db = open(
        c":memory:",
        sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
    );
    let image = sqlite_image();
    unsafe {
        let buffer = sqlite::sqlite3_malloc64(image.len() as u64).cast::<u8>();
        assert!(!buffer.is_null());
        std::ptr::copy_nonoverlapping(image.as_ptr(), buffer, image.len());
        assert_eq!(
            deserialize_api(
                db.cast(),
                c"main".as_ptr(),
                buffer,
                image.len() as i64,
                image.len() as i64,
                3
            ),
            sqlite::SQLITE_OK
        );
        execute(db, "INSERT INTO t VALUES(zeroblob(20000))");
        let mut size = -1;
        let direct = sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut size, 1);
        assert!(!direct.is_null());
        assert!(size > image.len() as i64);
        serialization::check_sqlite(
            std::slice::from_raw_parts(direct, size as usize),
            "SELECT max(length(x)) FROM t; PRAGMA integrity_check",
            "20000\nok",
        );
        let statement = prepare(db, c"SELECT length(x) FROM t WHERE typeof(x)='blob'");
        assert_eq!(sqlite::sqlite3_close_v2(db), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(statement, 0), 20000);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
}

#[test]
fn deserialize_defers_malformed_image_errors_until_sql_access() {
    let mut wal = sqlite_image();
    wal[18..20].fill(2);
    for (mut image, expected) in [
        (b"not a database".to_vec(), sqlite::SQLITE_NOTADB),
        (vec![b'x'; 2048], sqlite::SQLITE_NOTADB),
        (wal, sqlite::SQLITE_CANTOPEN),
    ] {
        let db = open(
            c":memory:",
            sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
        );
        execute(db, "CREATE TABLE old(x)");
        let pointer = image.as_mut_ptr();
        let size = image.len();
        assert_eq!(
            replace(db, Some(c"main"), &mut image, size, 0),
            sqlite::SQLITE_OK
        );
        let mut length = -1;
        assert_eq!(
            unsafe { sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut length, 1) },
            pointer
        );
        assert_eq!(length, size as i64);
        assert_eq!(exec(db, "SELECT name FROM sqlite_schema"), expected);
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
}

#[test]
fn deserialize_full_attachment_aborts_mako_commit() {
    let (_, database) = database();
    let _registration = register(c"model-deserialize-full", database).unwrap();
    let db = open(c"model-deserialize-full", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        db,
        "CREATE TABLE t(x); INSERT INTO t VALUES(99); ATTACH ':memory:' AS aux",
    );
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(
        replace(db, Some(c"AuX"), &mut image, size, 0),
        sqlite::SQLITE_OK
    );
    execute(
        db,
        "BEGIN; UPDATE main.t SET x=100; INSERT INTO aux.t VALUES(zeroblob(20000))",
    );
    assert_eq!(exec(db, "COMMIT"), sqlite::SQLITE_FULL);
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(db) }, 1);
    let peer = open(c"model-deserialize-full", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(scalar(peer, c"SELECT x FROM t"), 99);
    assert_eq!(scalar(db, c"SELECT count(*) FROM aux.t"), 1);
    execute(db,"BEGIN; UPDATE main.t SET x=101; UPDATE aux.t SET x=8; SAVEPOINT s; UPDATE aux.t SET x=9; ROLLBACK TO s; RELEASE s; COMMIT");
    assert_eq!(scalar(peer, c"SELECT x FROM t"), 101);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 8);
    assert_eq!(unsafe { sqlite::sqlite3_close(peer) }, sqlite::SQLITE_OK);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    serialization::check_sqlite(&image, "SELECT x FROM t; PRAGMA integrity_check", "8\nok");
}

#[test]
fn deserialize_replacement_waits_for_readers_and_backup() {
    let flags = sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE;
    let db = open(c":memory:", flags);
    let dest = open(c":memory:", flags);
    execute(db, "CREATE TABLE old(x); INSERT INTO old VALUES(5)");
    let mut image = sqlite_image();
    let size = image.len();
    let reader = prepare(db, c"SELECT x FROM old");
    unsafe {
        assert_eq!(sqlite::sqlite3_step(reader), sqlite::SQLITE_ROW);
        assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_column_int(reader, 0), 5);
        assert_eq!(sqlite::sqlite3_finalize(reader), sqlite::SQLITE_OK);
        let backup = sqlite::sqlite3_backup_init(dest, c"main".as_ptr(), db, c"main".as_ptr());
        assert!(!backup.is_null());
        assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(dest), sqlite::SQLITE_OK);
    }
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    execute(db, "UPDATE t SET x=8");
    let mut second = sqlite_image();
    assert_eq!(replace(db, None, &mut second, size, 0), sqlite::SQLITE_OK);
    assert_eq!(scalar(db, c"SELECT x FROM t"), 7);
    execute(db, "UPDATE t SET x=9");
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    serialization::check_sqlite(&image, "SELECT x FROM t", "8");
    serialization::check_sqlite(&second, "SELECT x FROM t", "9");
}

#[test]
fn deserialize_empty_buffer_and_catalog_metadata() {
    let db = open(
        c":memory:",
        sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
    );
    let mut image = vec![0; 32768];
    assert_eq!(replace(db, None, &mut image, 0, 0), sqlite::SQLITE_OK);
    let mut len = -1;
    let pointer = unsafe { sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut len, 1) };
    assert!(!pointer.is_null());
    assert_eq!(len, 0);
    execute(
        db,
        "CREATE TABLE t(x); INSERT INTO t VALUES(13); ATTACH ':memory:' AS aux",
    );
    let mut aux = sqlite_image();
    let size = aux.len();
    assert_eq!(
        replace(db, Some(c"aux"), &mut aux, size, 0),
        sqlite::SQLITE_OK
    );
    unsafe {
        for schema in [c"MAIN", c"aux"] {
            let filename = sqlite::sqlite3_db_filename(db, schema.as_ptr());
            assert!(!filename.is_null());
            assert_eq!(CStr::from_ptr(filename), c"");
        }
        let mode = prepare(db, c"PRAGMA main.journal_mode");
        assert_eq!(sqlite::sqlite3_step(mode), sqlite::SQLITE_ROW);
        assert_eq!(
            CStr::from_ptr(sqlite::sqlite3_column_text(mode, 0).cast()),
            c"memory"
        );
        assert_eq!(sqlite::sqlite3_finalize(mode), sqlite::SQLITE_OK);
        assert_eq!(
            sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut len, 1),
            pointer
        );
        assert!(len > 0);
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
    }
    serialization::check_sqlite(
        &image[..len as usize],
        "SELECT x FROM t; PRAGMA integrity_check",
        "13\nok",
    );
}

#[test]
fn deserialize_registered_attachment_preserves_its_persistent_identity() {
    let (backend, database) = database();
    let attached = Database::new(backend, 1, [32; 16]);
    attached.initialize().unwrap();
    let mut registration = register(c"model-deserialize-logical", database).unwrap();
    registration
        .configure_attachment("persisted", &attached)
        .unwrap();
    let db = open(c"model-deserialize-logical", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        db,
        "ATTACH 'persisted' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(40)",
    );
    let statement = prepare(db, c"SELECT x FROM aux.t");
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(
        replace(db, Some(c"aux"), &mut image, size, 0),
        sqlite::SQLITE_OK
    );
    unsafe {
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int(statement, 0), 7);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
    execute(
        db,
        "UPDATE aux.t SET x=9; DETACH aux; ATTACH 'persisted' AS aux",
    );
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 40);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    serialization::check_sqlite(&image, "SELECT x FROM t; PRAGMA integrity_check", "9\nok");
}

#[test]
fn deserialize_private_schema_changes_cannot_reach_shared_memory_peers() {
    let flags =
        sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE | sqlite::SQLITE_OPEN_URI;
    let name = c"file:deserialize-shared?mode=memory&cache=shared";
    let db = open(name, flags);
    let peer = open(name, flags);
    execute(
        db,
        "CREATE TABLE original(v); INSERT INTO original VALUES(33)",
    );
    let mut image = sqlite_image();
    let size = image.len();
    image.resize(32768, 0);
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    execute(db,"BEGIN; CREATE TABLE undone(v); ROLLBACK; CREATE TABLE fresh(x); INSERT INTO fresh VALUES(77)");
    assert_eq!(
        scalar(
            db,
            c"SELECT count(*) FROM sqlite_schema WHERE name='undone'"
        ),
        0
    );
    assert_eq!(scalar(db, c"SELECT x FROM fresh"), 77);
    assert_eq!(scalar(peer, c"SELECT v FROM original"), 33);
    assert_eq!(
        scalar(
            peer,
            c"SELECT count(*) FROM sqlite_schema WHERE name='fresh'"
        ),
        0
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(peer) }, sqlite::SQLITE_OK);
    let next = open(name, flags);
    assert_eq!(
        scalar(
            next,
            c"SELECT count(*) FROM sqlite_schema WHERE name='original'"
        ),
        0
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(next) }, sqlite::SQLITE_OK);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

#[test]
fn deserialize_main_keeps_registered_attachment_through_recovery() {
    let (backend, database) = database();
    let attached = Database::new(backend.clone(), 1, [32; 16]);
    attached.initialize().unwrap();
    let mut registration = register(c"model-image-coordinator", database).unwrap();
    registration
        .configure_attachment("persisted", &attached)
        .unwrap();
    let db = open(c"model-image-coordinator", sqlite::SQLITE_OPEN_READWRITE);
    execute(db,"CREATE TABLE t(x); INSERT INTO t VALUES(99); ATTACH 'persisted' AS aux; CREATE TABLE aux.t(x UNIQUE); INSERT INTO aux.t VALUES(40)");
    let statement = prepare(db, c"SELECT main.t.x + aux.t.x FROM main.t, aux.t");
    let mut image = sqlite_image();
    let size = image.len();
    image.resize(32768, 0);
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    unsafe {
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int(statement, 0), 47);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
    execute(
        db,
        "BEGIN; UPDATE main.t SET x=9; UPDATE aux.t SET x=41; ROLLBACK",
    );
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 7);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 40);
    execute(db,"BEGIN; UPDATE aux.t SET x=42; UPDATE main.t SET x=8; SAVEPOINT s; UPDATE aux.t SET x=43; UPDATE main.t SET x=10; ROLLBACK TO s; RELEASE s; COMMIT");
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 42);
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 8);
    execute(db,"BEGIN; CREATE TABLE main.scratch(v); CREATE TABLE aux.kept(v); INSERT INTO aux.kept SELECT x FROM main.t; COMMIT");
    execute(
        db,
        "BEGIN; CREATE TABLE main.undone(v); DROP TABLE aux.kept; ROLLBACK",
    );
    assert_eq!(
        scalar(
            db,
            c"SELECT count(*) FROM main.sqlite_schema WHERE name='undone'"
        ),
        0
    );
    assert_eq!(scalar(db, c"SELECT v FROM aux.kept"), 8);
    execute(db, "DETACH aux; ATTACH 'persisted' AS aux");
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 42);
    let mut length = -1;
    unsafe {
        assert!(!sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut length, 1).is_null());
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
    }
    serialization::check_sqlite(
        &image[..length as usize],
        "SELECT x FROM t; SELECT count(*) FROM scratch; PRAGMA integrity_check",
        "8\n0\nok",
    );
    drop(registration);
    drop(attached);
    let backend = reopen_image_backend(backend);
    for (namespace, expected) in [(31, 99), (32, 42)] {
        let db = Database::new(backend.clone(), 1, [namespace; 16]);
        let registration = register(c"image-recovered", db).unwrap();
        let handle = open(c"image-recovered", sqlite::SQLITE_OPEN_READWRITE);
        assert_eq!(scalar(handle, c"SELECT x FROM t"), expected);
        assert_eq!(
            scalar(
                handle,
                c"SELECT count(*) FROM sqlite_schema WHERE name='scratch'"
            ),
            0
        );
        if namespace == 32 {
            assert_eq!(scalar(handle, c"SELECT v FROM kept"), 8);
        }
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
        drop(registration);
    }
}

#[test]
fn deserialize_main_capacity_error_preserves_registered_attachment() {
    let (backend, database) = database();
    let attached = Database::new(backend, 1, [33; 16]);
    attached.initialize().unwrap();
    let mut registration = register(c"model-main-full", database).unwrap();
    registration
        .configure_attachment("persisted", &attached)
        .unwrap();
    let db = open(c"model-main-full", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        db,
        "ATTACH 'persisted' AS aux; CREATE TABLE aux.t(x UNIQUE); INSERT INTO aux.t VALUES(22)",
    );
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    execute(
        db,
        "BEGIN; UPDATE aux.t SET x=23; INSERT INTO main.t VALUES(zeroblob(20000))",
    );
    assert_eq!(exec(db, "COMMIT"), sqlite::SQLITE_FULL);
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(db) }, 1);
    assert_eq!(scalar(db, c"SELECT count(*) FROM main.t"), 1);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 22);
    execute(db,"BEGIN; SAVEPOINT s; UPDATE main.t SET x=10; UPDATE aux.t SET x=24; ROLLBACK TO s; RELEASE s; COMMIT");
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 7);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 22);
    execute(db, "BEGIN; UPDATE main.t SET x=11; UPDATE aux.t SET x=25");
    assert_eq!(
        exec(db, "INSERT INTO main.t(rowid,x) VALUES(2,12),(1,13)"),
        sqlite::SQLITE_CONSTRAINT
    );
    assert_eq!(scalar(db, c"SELECT count(*) FROM main.t"), 1);
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 11);
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 25);
    execute(db, "ROLLBACK; UPDATE aux.t SET x=25");
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    serialization::check_sqlite(&image, "SELECT x FROM t; PRAGMA integrity_check", "7\nok");
}

#[test]
fn deserialize_main_reserves_only_connected_catalogs() {
    let (backend, database) = database();
    let attached = Database::new(backend, 1, [34; 16]);
    attached.initialize().unwrap();
    let mut registration = register(c"model-image-locks", database).unwrap();
    registration
        .configure_attachment("persisted", &attached)
        .unwrap();
    let _other_registration = register(c"model-image-aux", attached).unwrap();
    let db = open(c"model-image-locks", sqlite::SQLITE_OPEN_READWRITE);
    let original = open(c"model-image-locks", sqlite::SQLITE_OPEN_READWRITE);
    let other = open(c"model-image-aux", sqlite::SQLITE_OPEN_READWRITE);
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    execute(db, "ATTACH 'persisted' AS aux; CREATE TABLE aux.t(x)");
    execute(original, "BEGIN IMMEDIATE");
    execute(db, "BEGIN IMMEDIATE");
    assert_eq!(exec(other, "BEGIN IMMEDIATE"), sqlite::SQLITE_BUSY);
    execute(db, "ROLLBACK");
    execute(other, "BEGIN IMMEDIATE; ROLLBACK");
    execute(original, "ROLLBACK");
    for handle in [db, original, other] {
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
    }
}

pub(super) fn mixed_unknown_commit(
    database: Database,
    attached: Database,
    lose_reply: impl FnOnce(),
) {
    let mut registration = register(c"model-image-unknown", database).unwrap();
    registration
        .configure_attachment("persisted", &attached)
        .unwrap();
    let db = open(c"model-image-unknown", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        db,
        "ATTACH 'persisted' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(10)",
    );
    let mut image = sqlite_image();
    let size = image.len();
    assert_eq!(replace(db, None, &mut image, size, 0), sqlite::SQLITE_OK);
    execute(db, "BEGIN; UPDATE main.t SET x=8; UPDATE aux.t SET x=x+1");
    let commit = prepare(db, c"COMMIT");
    lose_reply();
    unsafe {
        assert_eq!(sqlite::sqlite3_step(commit), sqlite::SQLITE_IOERR);
        let error = mako_sql_capi::storage_error(&*db).unwrap();
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let id = error.transaction_id().unwrap();
        assert_eq!(mako_sql_capi::resolve(&*db, id).unwrap(), Outcome::Commit);
        assert_eq!(sqlite::sqlite3_step(commit), sqlite::SQLITE_IOERR);
        assert_eq!(sqlite::sqlite3_finalize(commit), sqlite::SQLITE_IOERR);
        assert_eq!(exec(db, "SELECT x FROM main.t"), sqlite::SQLITE_IOERR);
        assert_eq!(exec(db, "UPDATE aux.t SET x=x+1"), sqlite::SQLITE_IOERR);
        let mut len = 0;
        assert!(sqlite::sqlite3_serialize(db, c"main".as_ptr(), &mut len, 1).is_null());
        assert_eq!(len, -1);
        assert_eq!(sqlite::sqlite3_errcode(db), sqlite::SQLITE_IOERR);
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
    }
    serialization::check_sqlite(&image, "SELECT x FROM t; PRAGMA integrity_check", "7\nok");
    let peer = open(c"model-image-unknown", sqlite::SQLITE_OPEN_READWRITE);
    execute(peer, "ATTACH 'persisted' AS aux");
    assert_eq!(scalar(peer, c"SELECT x FROM aux.t"), 11);
    assert_eq!(unsafe { sqlite::sqlite3_close(peer) }, sqlite::SQLITE_OK);
}
