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
