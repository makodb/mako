//! Public SQLite ABI calls through the production registry, adapter and KV model.
#[path = "../../../crates/mako-kv/tests/support/memory_backend.rs"]
mod memory_backend;
use mako_kv::{ErrorKind, Outcome};
use mako_sql::Database;
use mako_sql_capi::{register, sqlite};
use memory_backend::MemoryBackend;
use std::{
    ffi::{CStr, CString},
    sync::Arc,
};

#[path = "support/serialize_model.rs"]
mod serialization;

#[path = "support/backup_model.rs"]
mod backup;

#[path = "support/private_attach.rs"]
mod private_attach;

#[path = "support/private_open_model.rs"]
mod private_open;

#[path = "support/deserialize_model.rs"]
mod deserialization;

fn two_catalog_backend() -> Arc<MemoryBackend> {
    Arc::new(MemoryBackend::new([1, 2]))
}

fn reopen_sql_backend(backend: Arc<MemoryBackend>) -> Arc<MemoryBackend> {
    backend
}

fn database() -> (Arc<MemoryBackend>, Database) {
    let backend = Arc::new(MemoryBackend::new([1]));
    let database = Database::new(backend.clone(), 1, [31; 16]);
    database.initialize().unwrap();
    (backend, database)
}
fn open(name: &CStr, flags: i32) -> *mut sqlite::sqlite3 {
    let mut handle = std::ptr::null_mut();
    assert_eq!(
        unsafe { sqlite::sqlite3_open_v2(name.as_ptr(), &mut handle, flags, std::ptr::null()) },
        sqlite::SQLITE_OK
    );
    assert!(!handle.is_null());
    handle
}
fn exec(handle: *mut sqlite::sqlite3, sql: &str) -> i32 {
    let sql = CString::new(sql).unwrap();
    unsafe {
        sqlite::sqlite3_exec(
            handle,
            sql.as_ptr(),
            None,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
}
fn execute(handle: *mut sqlite::sqlite3, sql: &str) {
    assert_eq!(
        exec(handle, sql),
        sqlite::SQLITE_OK,
        "{sql}: {:?}",
        unsafe { CStr::from_ptr(sqlite::sqlite3_errmsg(handle)) }
    );
}
fn prepare(handle: *mut sqlite::sqlite3, sql: &CStr) -> *mut sqlite::sqlite3_stmt {
    let mut stmt = std::ptr::null_mut();
    assert_eq!(
        unsafe {
            sqlite::sqlite3_prepare_v2(handle, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut())
        },
        sqlite::SQLITE_OK
    );
    assert!(!stmt.is_null());
    stmt
}
fn scalar(handle: *mut sqlite::sqlite3, sql: &CStr) -> i64 {
    let stmt = prepare(handle, sql);
    unsafe {
        assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_ROW);
        let value = sqlite::sqlite3_column_int64(stmt, 0);
        assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_finalize(stmt), sqlite::SQLITE_OK);
        value
    }
}

#[test]
fn unused_utf16_builtin_registration_preserves_schema_indexes() {
    unsafe extern "C" fn compare(
        calls: *mut std::ffi::c_void,
        _: i32,
        _: *const std::ffi::c_void,
        _: i32,
        _: *const std::ffi::c_void,
    ) -> i32 {
        unsafe { *calls.cast::<usize>() += 1 };
        -1
    }
    for name in [c"BINARY", c"NOCASE", c"RTRIM"] {
        for encoding in [2, 3] {
            for remove in [false, true] {
                let (_, database) = database();
                let _registration = register(c"model-capi-builtin", database).unwrap();
                let handle = open(c"model-capi-builtin", sqlite::SQLITE_OPEN_READWRITE);
                let mut calls = 0usize;
                assert_eq!(
                    unsafe {
                        sqlite::sqlite3_create_collation_v2(
                            handle,
                            name.as_ptr(),
                            encoding,
                            (&mut calls as *mut usize).cast(),
                            if remove { None } else { Some(compare) },
                            None,
                        )
                    },
                    sqlite::SQLITE_OK
                );
                execute(handle, &format!(
                    "CREATE TABLE t(v TEXT COLLATE {}); CREATE INDEX idx ON t(v); INSERT INTO t VALUES('b'),('a')",
                    name.to_str().unwrap()
                ));
                assert_eq!(
                    scalar(handle, c"SELECT group_concat(v,'')='ab' FROM (SELECT v FROM t INDEXED BY idx ORDER BY v)"),
                    1
                );
                assert_eq!(calls, 0);
                assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
            }
        }
    }
}

#[test]
fn utf16_collation_orders_stored_text_through_the_kv_model() {
    struct State {
        encoding: i32,
        calls: usize,
        valid: bool,
    }
    unsafe extern "C" fn compare(
        context: *mut std::ffi::c_void,
        left_size: i32,
        left: *const std::ffi::c_void,
        right_size: i32,
        right: *const std::ffi::c_void,
    ) -> i32 {
        let state = unsafe { &mut *context.cast::<State>() };
        state.calls += 1;
        if left_size < 0 || right_size < 0 || left_size % 2 != 0 || right_size % 2 != 0 {
            state.valid = false;
            return 0;
        }
        if state.encoding == 8 && (left as usize | right as usize) & 1 != 0 {
            state.valid = false;
            return 0;
        }
        let little_endian = match state.encoding {
            2 => true,
            3 => false,
            _ => cfg!(target_endian = "little"),
        };
        let decode = |pointer: *const std::ffi::c_void, size: i32| {
            unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size as usize) }
                .chunks_exact(2)
                .map(|pair| {
                    let bytes = [pair[0], pair[1]];
                    if little_endian {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    }
                })
                .collect::<Vec<_>>()
        };
        decode(left, left_size).cmp(&decode(right, right_size)) as i32
    }
    for encoding in [2, 3, 4, 8] {
        let (_, database) = database();
        let _registration = register(c"model-capi-collation", database).unwrap();
        let handle = open(c"model-capi-collation", sqlite::SQLITE_OPEN_READWRITE);
        let mut state = State {
            encoding,
            calls: 0,
            valid: true,
        };
        unsafe {
            assert_eq!(
                sqlite::sqlite3_create_collation_v2(
                    handle,
                    c"text16".as_ptr(),
                    encoding,
                    (&mut state as *mut State).cast(),
                    Some(compare),
                    None,
                ),
                sqlite::SQLITE_OK
            );
        }
        execute(handle, "CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT); INSERT INTO t VALUES(1,'😀'),(2,'é'),(3,'a'||char(0)||'z'),(4,'a'),(5,'中')");
        let stmt = prepare(handle, c"SELECT id FROM t ORDER BY v COLLATE text16");
        unsafe {
            for expected in [4, 3, 2, 5, 1] {
                assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_ROW);
                assert_eq!(sqlite::sqlite3_column_int(stmt, 0), expected);
            }
            assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_DONE);
            assert_eq!(sqlite::sqlite3_finalize(stmt), sqlite::SQLITE_OK);
            assert_eq!(sqlite::sqlite3_close(handle), sqlite::SQLITE_OK);
        }
        assert!(state.calls > 0 && state.valid, "encoding={encoding}");
    }
}

#[test]
fn prepared_statement_keeps_model_alive_after_unregister_and_close_v2() {
    let (backend, database) = database();
    let weak = Arc::downgrade(&backend);
    drop(backend);
    let registration = register(c"model-capi-lifetime", database).unwrap();
    let handle = open(c"model-capi-lifetime", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(id INTEGER PRIMARY KEY,n INTEGER); CREATE INDEX by_n ON t(n); INSERT INTO t VALUES(1,10),(2,20); ALTER TABLE t ADD COLUMN extra INTEGER DEFAULT 7");
    assert_eq!(scalar(handle, c"SELECT sum(extra) FROM t"), 14);
    let stmt = prepare(
        handle,
        c"SELECT id FROM t INDEXED BY by_n WHERE n>=?1 ORDER BY n",
    );
    unsafe {
        assert_eq!(sqlite::sqlite3_bind_int64(stmt, 1, 10), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(stmt, 0), 1);
        assert_eq!(sqlite::sqlite3_close(handle), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_close_v2(handle), sqlite::SQLITE_OK);
        drop(registration);
        assert!(weak.upgrade().is_some());
        assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int64(stmt, 0), 2);
        assert_eq!(sqlite::sqlite3_step(stmt), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_finalize(stmt), sqlite::SQLITE_OK);
    }
    assert!(weak.upgrade().is_none());
}

#[test]
fn failed_statement_and_savepoint_leave_prior_transaction_writes() {
    let (_, database) = database();
    let _registration = register(c"model-capi-rollback", database).unwrap();
    let handle = open(c"model-capi-rollback", sqlite::SQLITE_OPEN_READWRITE);
    execute(handle, "CREATE TABLE t(id INTEGER PRIMARY KEY,n INTEGER UNIQUE); BEGIN; INSERT INTO t VALUES(1,10); SAVEPOINT s; INSERT INTO t VALUES(2,20)");
    assert_eq!(
        exec(handle, "INSERT INTO t VALUES(3,30),(4,10)"),
        sqlite::SQLITE_CONSTRAINT
    );
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(handle) }, 0);
    assert_eq!(scalar(handle, c"SELECT sum(n) FROM t"), 30);
    execute(handle, "ROLLBACK TO s; RELEASE s; COMMIT");
    assert_eq!(scalar(handle, c"SELECT sum(n) FROM t"), 10);
    assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
}

#[test]
fn readonly_and_unregistered_opens_preserve_existing_handles() {
    let (_, database) = database();
    let registration = register(c"model-capi-permissions", database).unwrap();
    let writable = open(c"model-capi-permissions", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        writable,
        "CREATE TABLE t(n INTEGER); INSERT INTO t VALUES(17)",
    );
    assert_eq!(
        unsafe { sqlite::sqlite3_close(writable) },
        sqlite::SQLITE_OK
    );
    let readonly = open(c"model-capi-permissions", sqlite::SQLITE_OPEN_READONLY);
    assert_eq!(exec(readonly, "UPDATE t SET n=18"), sqlite::SQLITE_READONLY);
    drop(registration);
    let mut missing = std::ptr::null_mut();
    assert_eq!(
        unsafe { sqlite::sqlite3_open(c"model-capi-permissions".as_ptr(), &mut missing) },
        sqlite::SQLITE_CANTOPEN
    );
    assert!(!missing.is_null());
    assert_eq!(unsafe { sqlite::sqlite3_close(missing) }, sqlite::SQLITE_OK);
    assert_eq!(scalar(readonly, c"SELECT n FROM t"), 17);
    assert_eq!(
        unsafe { sqlite::sqlite3_close(readonly) },
        sqlite::SQLITE_OK
    );
}

#[test]
fn unknown_commit_keeps_c_api_fenced_after_resolution() {
    let (backend, database) = database();
    let _registration = register(c"model-capi-unknown", database).unwrap();
    let handle = open(c"model-capi-unknown", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        handle,
        "CREATE TABLE t(n INTEGER); INSERT INTO t VALUES(0); BEGIN",
    );
    let write = prepare(handle, c"UPDATE t SET n=n+1");
    assert_eq!(unsafe { sqlite::sqlite3_step(write) }, sqlite::SQLITE_DONE);
    backend.lose_next_commit_reply();
    let commit = prepare(handle, c"COMMIT");
    assert_eq!(
        unsafe { sqlite::sqlite3_step(commit) },
        sqlite::SQLITE_IOERR
    );
    let error = mako_sql_capi::storage_error(unsafe { &*handle }).unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(
        mako_sql_capi::resolve(unsafe { &*handle }, id).unwrap(),
        Outcome::Commit
    );
    assert_eq!(
        unsafe { sqlite::sqlite3_step(commit) },
        sqlite::SQLITE_IOERR
    );
    assert_eq!(unsafe { sqlite::sqlite3_step(write) }, sqlite::SQLITE_IOERR);
    assert_eq!(exec(handle, "SELECT 1"), sqlite::SQLITE_IOERR);
    assert_eq!(
        mako_sql_capi::storage_error(unsafe { &*handle })
            .unwrap()
            .transaction_id(),
        Some(id)
    );
    unsafe {
        assert_eq!(sqlite::sqlite3_finalize(commit), sqlite::SQLITE_IOERR);
        assert_eq!(sqlite::sqlite3_finalize(write), sqlite::SQLITE_IOERR);
        assert_eq!(sqlite::sqlite3_close(handle), sqlite::SQLITE_OK);
    }
    let fresh = open(c"model-capi-unknown", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(scalar(fresh, c"SELECT n FROM t"), 1);
    assert_eq!(unsafe { sqlite::sqlite3_close(fresh) }, sqlite::SQLITE_OK);
}

#[test]
fn deserialize_mixed_unknown_commit() {
    let (backend, database) = database();
    let attached = Database::new(backend.clone(), 1, [35; 16]);
    attached.initialize().unwrap();
    deserialization::mixed_unknown_commit(database, attached, || backend.lose_next_commit_reply());
}

#[test]
fn private_attach_unknown_commit() {
    let (backend, database) = database();
    private_attach::unknown_commit(database, || backend.lose_next_commit_reply());
}

#[test]
fn private_attach_rejects_independent_transactions() {
    let (_, first) = database();
    let (_, second) = database();
    let _first = register(c"private-attach-a", first).unwrap();
    let _second = register(c"private-attach-b", second).unwrap();
    let db = open(
        c":memory:",
        sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE,
    );
    execute(
        db,
        "ATTACH 'private-attach-a' AS a; CREATE TABLE a.t(x); BEGIN; INSERT INTO a.t VALUES(3)",
    );
    assert_eq!(
        exec(db, "ATTACH 'private-attach-b' AS b"),
        sqlite::SQLITE_ERROR
    );
    execute(db, "COMMIT");
    assert_eq!(scalar(db, c"SELECT x FROM a.t"), 3);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}
