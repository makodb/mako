use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    // The public SQLite declaration is the compatibility contract, including
    // its 64-bit output size and pointer return value.
    #[link_name = "sqlite3_serialize"]
    fn serialize_api(
        db: *mut std::ffi::c_void,
        schema: *const std::ffi::c_char,
        size: *mut i64,
        flags: u32,
    ) -> *mut u8;
}

fn image(handle: *mut sqlite::sqlite3, schema: &CStr) -> Vec<u8> {
    let mut size = -1;
    let data = unsafe { serialize_api(handle.cast(), schema.as_ptr(), &mut size, 0) };
    assert!(!data.is_null(), "{:?}", unsafe {
        CStr::from_ptr(sqlite::sqlite3_errmsg(handle))
    });
    assert!(size >= 512 && size % 512 == 0);
    let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec();
    unsafe { sqlite::sqlite3_free(data.cast()) };
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    bytes
}

pub(super) fn check_sqlite(bytes: &[u8], sql: &str, expected: &str) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "mako-serialize-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("image.db");
    std::fs::write(&path, bytes).unwrap();
    let binary = std::env::var_os("MAKO_SQLITE_ORACLE")
        .expect("serialization comparisons require the pinned SQLite oracle");
    let library = std::path::PathBuf::from(binary)
        .parent()
        .unwrap()
        .join("libsqlite3.so");
    let result = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/sql/oracles/serialization_image.py"
        ))
        .arg(library)
        .arg(&path)
        .arg(sql)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn serialization_copies_raw_records_and_private_changes_without_committing() {
    let (_, database) = database();
    let _registration = register(c"model-serialize-private", database).unwrap();
    let handle = open(c"model-serialize-private", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(v TEXT UNIQUE, b BLOB); INSERT INTO t(rowid,v,b) VALUES(-7,'old',x'ff00'); CREATE TABLE wr(k TEXT PRIMARY KEY,v INTEGER) WITHOUT ROWID; INSERT INTO wr VALUES('key',42); PRAGMA user_version=123; PRAGMA application_id=456; BEGIN; INSERT INTO t(rowid,v,b) VALUES(10007,'private',x'00fe'); CREATE INDEX by_b ON t(b)");
    let schema = scalar(handle, c"PRAGMA schema_version");
    let changes = unsafe { sqlite::sqlite3_total_changes64(handle) };
    let bytes = image(handle, c"main");
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(handle) }, 0);
    assert_eq!(unsafe { sqlite::sqlite3_total_changes64(handle) }, changes);
    assert_eq!(scalar(handle, c"PRAGMA schema_version"), schema);
    check_sqlite(&bytes, "SELECT rowid,v,hex(b) FROM t ORDER BY rowid; SELECT * FROM wr; PRAGMA integrity_check; PRAGMA user_version; PRAGMA application_id", "-7|old|FF00\n10007|private|00FE\nkey|42\nok\n123\n456");
    execute(handle, "ROLLBACK");
    assert_eq!(scalar(handle, c"SELECT count(*) FROM t"), 1);
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_does_not_call_application_collations() {
    unsafe extern "C" fn compare(
        context: *mut std::ffi::c_void,
        na: i32,
        a: *const std::ffi::c_void,
        nb: i32,
        b: *const std::ffi::c_void,
    ) -> i32 {
        let calls = unsafe { &mut *context.cast::<usize>() };
        *calls += 1;
        let a = unsafe { std::slice::from_raw_parts(a.cast::<u8>(), na as usize) };
        let b = unsafe { std::slice::from_raw_parts(b.cast::<u8>(), nb as usize) };
        b.cmp(a) as i32
    }
    let (_, database) = database();
    let _registration = register(c"model-serialize-collation", database).unwrap();
    let handle = open(c"model-serialize-collation", sqlite::SQLITE_OPEN_READWRITE);
    let mut calls = 0usize;
    assert_eq!(
        unsafe {
            sqlite::sqlite3_create_collation_v2(
                handle,
                c"reverse".as_ptr(),
                1,
                (&mut calls as *mut usize).cast(),
                Some(compare),
                None,
            )
        },
        sqlite::SQLITE_OK
    );
    execute(handle, "CREATE TABLE t(v TEXT); CREATE INDEX by_v ON t(v COLLATE reverse); WITH RECURSIVE c(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM c WHERE x<512) INSERT INTO t SELECT printf('%05d',x) FROM c");
    calls = 0;
    let bytes = image(handle, c"main");
    assert_eq!(
        calls, 0,
        "serialization must copy stored order without invoking callbacks"
    );
    check_sqlite(&bytes, "SELECT count(*) FROM t NOT INDEXED; SELECT v FROM t INDEXED BY by_v ORDER BY v COLLATE reverse LIMIT 3; PRAGMA integrity_check", "512\n00512\n00511\n00510\nok");
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_preserves_auto_vacuum_geometry_and_overflow() {
    let (_, database) = database();
    let _registration = register(c"model-serialize-geometry", database).unwrap();
    let handle = open(c"model-serialize-geometry", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "PRAGMA page_size=512; PRAGMA auto_vacuum=INCREMENTAL; CREATE TABLE t(v BLOB); INSERT INTO t(rowid,v) VALUES(10007,zeroblob(10000))");
    let bytes = image(handle, c"main");
    check_sqlite(&bytes, "PRAGMA auto_vacuum; PRAGMA page_size; SELECT rowid,length(v) FROM t; PRAGMA integrity_check", "2\n512\n10007|10000\nok");
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_does_not_execute_overridden_sql_functions() {
    unsafe extern "C" fn count(
        context: *mut std::ffi::c_void,
        _: i32,
        _: *mut *mut std::ffi::c_void,
    ) {
        let calls = unsafe { &mut *sqlite::sqlite3_user_data(context).cast::<usize>() };
        *calls += 1;
        unsafe { sqlite::sqlite3_result_int64(context, 123) };
    }
    let (_, database) = database();
    let _registration = register(c"model-serialize-function", database).unwrap();
    let handle = open(c"model-serialize-function", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(x); INSERT INTO t VALUES(42)");
    let mut calls = 0usize;
    let callback = unsafe {
        std::mem::transmute::<
            unsafe extern "C" fn(*mut std::ffi::c_void, i32, *mut *mut std::ffi::c_void),
            unsafe extern "C" fn(),
        >(count)
    };
    assert_eq!(
        unsafe {
            sqlite::sqlite3_create_function_v2(
                handle,
                c"count".as_ptr(),
                0,
                1,
                (&mut calls as *mut usize).cast(),
                Some(callback),
                None,
                None,
                None,
            )
        },
        sqlite::SQLITE_OK
    );
    assert_eq!(scalar(handle, c"SELECT count(*) FROM t"), 123);
    assert_eq!(calls, 1);
    calls = 0;
    let bytes = image(handle, c"main");
    assert_eq!(calls, 0, "serialization must not run application functions");
    check_sqlite(&bytes, "SELECT x FROM t; PRAGMA integrity_check", "42\nok");
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_flags_names_and_diagnostics_match_sqlite() {
    let (_, database) = database();
    let _registration = register(c"model-serialize-flags", database).unwrap();
    let handle = open(c"model-serialize-flags", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(x); INSERT INTO t VALUES(42)");
    let expected = image(handle, c"main").len() as i64;
    let mut size = -777;
    let data = unsafe { serialize_api(handle.cast(), std::ptr::null(), &mut size, 1) };
    assert!(data.is_null());
    assert_eq!(size, expected);
    assert_eq!(exec(handle, "SELECT missing_column"), sqlite::SQLITE_ERROR);
    for schema in [c"absent", c"temp"] {
        size = -777;
        let data = unsafe { serialize_api(handle.cast(), schema.as_ptr(), &mut size, 0) };
        assert!(data.is_null());
        assert_eq!(size, -1);
        assert_eq!(
            unsafe { sqlite::sqlite3_errcode(handle) },
            sqlite::SQLITE_ERROR
        );
    }
    let data = unsafe { serialize_api(handle.cast(), c"MAIN".as_ptr(), std::ptr::null_mut(), 2) };
    assert!(!data.is_null());
    unsafe { sqlite::sqlite3_free(data.cast()) };
    assert_eq!(
        unsafe { sqlite::sqlite3_errcode(handle) },
        sqlite::SQLITE_OK
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_of_temp_preserves_uncommitted_native_pages() {
    let (_, database) = database();
    let _registration = register(c"model-serialize-temp", database).unwrap();
    let handle = open(c"model-serialize-temp", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        handle,
        "CREATE TEMP TABLE t(x); INSERT INTO temp.t VALUES(1); BEGIN; INSERT INTO temp.t VALUES(2)",
    );
    let bytes = image(handle, c"temp");
    check_sqlite(
        &bytes,
        "SELECT x FROM t ORDER BY x; PRAGMA integrity_check",
        "1\n2\nok",
    );
    execute(handle, "ROLLBACK");
    assert_eq!(scalar(handle, c"SELECT count(*) FROM temp.t"), 1);
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_empty_database_does_not_prevent_later_writes() {
    let (_, database) = database();
    let _registration = register(c"model-serialize-empty", database).unwrap();
    let handle = open(c"model-serialize-empty", sqlite::SQLITE_OPEN_READWRITE);
    let bytes = image(handle, c"main");
    check_sqlite(
        &bytes,
        "SELECT count(*) FROM sqlite_schema; PRAGMA integrity_check",
        "0\nok",
    );
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(handle) }, 1);
    execute(handle, "CREATE TABLE t(x); INSERT INTO t VALUES(7)");
    assert_eq!(scalar(handle, c"SELECT x FROM t"), 7);
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_reports_its_pragma_helper_to_trace_callbacks() {
    unsafe extern "C" fn trace(
        event: u32,
        context: *mut std::ffi::c_void,
        statement: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
    ) -> i32 {
        let events = unsafe { &mut *context.cast::<Vec<(u32, String)>>() };
        let sql = unsafe { sqlite::sqlite3_sql(statement.cast()) };
        let sql = if sql.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(sql) }
                .to_string_lossy()
                .into_owned()
        };
        events.push((event, sql));
        0
    }
    let (_, database) = database();
    let _registration = register(c"model-serialize-trace", database).unwrap();
    let handle = open(c"model-serialize-trace", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(x); INSERT INTO t VALUES(42)");
    let mut events = Vec::<(u32, String)>::new();
    assert_eq!(
        unsafe {
            sqlite::sqlite3_trace_v2(
                handle,
                1 | 2 | 4,
                Some(trace),
                (&mut events as *mut Vec<(u32, String)>).cast(),
            )
        },
        sqlite::SQLITE_OK
    );
    let bytes = image(handle, c"main");
    assert_eq!(
        unsafe { sqlite::sqlite3_trace_v2(handle, 0, None, std::ptr::null_mut()) },
        sqlite::SQLITE_OK
    );
    assert_eq!(
        events,
        [
            (1, "PRAGMA \"main\".page_count".into()),
            (4, "PRAGMA \"main\".page_count".into()),
            (2, "PRAGMA \"main\".page_count".into())
        ]
    );
    assert!(unsafe { sqlite::sqlite3_next_stmt(handle, std::ptr::null_mut()) }.is_null());
    check_sqlite(&bytes, "SELECT x FROM t; PRAGMA integrity_check", "42\nok");
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn serialization_selects_attached_catalog_and_retains_readonly_access() {
    let (backend, database) = database();
    let attached = Database::new(backend, 1, [32; 16]);
    attached.initialize().unwrap();
    let mut registration = register(c"model-serialize-attach", database).unwrap();
    registration
        .configure_attachment("exported", &attached)
        .unwrap();
    let handle = open(c"model-serialize-attach", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(x); INSERT INTO t VALUES(1); ATTACH 'exported' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(2); BEGIN; INSERT INTO aux.t VALUES(3)");
    check_sqlite(
        &image(handle, c"aux"),
        "SELECT x FROM t ORDER BY x; PRAGMA integrity_check",
        "2\n3\nok",
    );
    check_sqlite(
        &image(handle, c"main"),
        "SELECT x FROM t; PRAGMA integrity_check",
        "1\nok",
    );
    execute(handle, "ROLLBACK");
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
    let handle = open(c"model-serialize-attach", sqlite::SQLITE_OPEN_READONLY);
    check_sqlite(
        &image(handle, c"main"),
        "SELECT x FROM t; PRAGMA integrity_check",
        "1\nok",
    );
    assert_eq!(
        exec(handle, "INSERT INTO t VALUES(99)"),
        sqlite::SQLITE_READONLY
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}
