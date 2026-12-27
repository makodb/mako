use super::{exec, execute, open, scalar, support};
use mako_sql::Database;
use mako_sql_capi::{ffi, register, runtime, sqlite};
use std::sync::Arc;

#[test]
fn configuration_preserves_open_connections_and_attachment_ownership() {
    let backend = Arc::new(support::Cluster::new_sql());
    let main = Database::new(backend.clone(), 1, [81; 16]);
    let target = Database::new(backend.clone(), 1, [82; 16]);
    let other = Database::new(backend, 1, [83; 16]);
    main.initialize().unwrap();
    target.initialize().unwrap();
    other.initialize().unwrap();
    let mut main = register(c"attachment-config-main", main).unwrap();
    let target = register(c"attachment-config-target", target).unwrap();
    let other = register(c"attachment-config-other", other).unwrap();
    let old = open(c"attachment-config-main", sqlite::SQLITE_OPEN_READWRITE);
    execute(old, "CREATE TABLE t(x); INSERT INTO t VALUES(11)");
    let peer = open(c"attachment-config-target", sqlite::SQLITE_OPEN_READWRITE);
    execute(peer, "CREATE TABLE t(x); INSERT INTO t VALUES(47)");
    assert_eq!(
        exec(old, "ATTACH 'configured' AS aux"),
        sqlite::SQLITE_ERROR
    );
    let mut error = std::ptr::null_mut();
    unsafe {
        for (destination, name, source, expected) in [
            (
                std::ptr::null_mut(),
                c"configured".as_ptr(),
                &target as *const _,
                sqlite::SQLITE_MISUSE,
            ),
            (
                &mut main as *mut _,
                c"configured".as_ptr(),
                std::ptr::null(),
                sqlite::SQLITE_MISUSE,
            ),
            (
                &mut main as *mut _,
                std::ptr::null(),
                &target as *const _,
                sqlite::SQLITE_MISUSE,
            ),
            (
                &mut main as *mut _,
                c"".as_ptr(),
                &target as *const _,
                sqlite::SQLITE_ERROR,
            ),
            (
                &mut main as *mut _,
                c":memory:".as_ptr(),
                &target as *const _,
                sqlite::SQLITE_ERROR,
            ),
        ] {
            assert_eq!(
                runtime::mako_sql_catalog_configure_attachment(
                    destination,
                    name,
                    source,
                    &mut error
                ),
                expected
            );
            assert!(!error.is_null());
            assert_eq!(ffi::mako_sql_error_kind(error), 0);
            ffi::mako_sql_error_free(error);
            error = std::ptr::null_mut();
        }
    }
    unsafe {
        assert_eq!(
            runtime::mako_sql_catalog_configure_attachment(
                &mut main,
                c"configured".as_ptr(),
                &target,
                &mut error,
            ),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
    }
    // A connection opened before configuration must not silently gain access.
    assert_eq!(
        exec(old, "ATTACH 'configured' AS aux"),
        sqlite::SQLITE_ERROR
    );
    assert_eq!(scalar(old, c"SELECT x FROM t"), 11);
    let new = open(c"attachment-config-main", sqlite::SQLITE_OPEN_READWRITE);
    execute(new, "ATTACH 'configured' AS aux");
    assert_eq!(scalar(new, c"SELECT x FROM aux.t"), 47);
    execute(
        new,
        "BEGIN; INSERT INTO main.t VALUES(12); INSERT INTO aux.t VALUES(48); ROLLBACK",
    );
    assert_eq!(scalar(new, c"SELECT sum(x) FROM main.t"), 11);
    assert_eq!(scalar(new, c"SELECT sum(x) FROM aux.t"), 47);
    unsafe {
        assert_eq!(
            runtime::mako_sql_catalog_configure_attachment(
                &mut main,
                c"configured".as_ptr(),
                &target,
                &mut error,
            ),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
        assert_eq!(
            runtime::mako_sql_catalog_configure_attachment(
                &mut main,
                c"configured".as_ptr(),
                &other,
                &mut error,
            ),
            sqlite::SQLITE_ERROR
        );
        assert!(!error.is_null());
        assert_eq!(ffi::mako_sql_error_kind(error), 0);
        ffi::mako_sql_error_free(error);
        error = std::ptr::null_mut();
        let same = &mut main as *mut _;
        assert_eq!(
            runtime::mako_sql_catalog_configure_attachment(
                same,
                c"self-alias".as_ptr(),
                same,
                &mut error,
            ),
            sqlite::SQLITE_OK
        );
        assert!(error.is_null());
    }
    let later = open(c"attachment-config-main", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        later,
        "ATTACH 'configured' AS aux; ATTACH 'self-alias' AS same",
    );
    assert_eq!(scalar(later, c"SELECT x FROM aux.t"), 47);
    assert_eq!(scalar(later, c"SELECT x FROM same.t"), 11);
    drop(target);
    drop(main);
    drop(other);
    assert_eq!(scalar(new, c"SELECT x FROM aux.t"), 47);
    execute(
        later,
        "BEGIN; UPDATE main.t SET x=21; UPDATE aux.t SET x=57; COMMIT",
    );
    assert_eq!(scalar(old, c"SELECT x FROM t"), 21);
    assert_eq!(scalar(peer, c"SELECT x FROM t"), 57);
    for db in [old, new, later, peer] {
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
}
