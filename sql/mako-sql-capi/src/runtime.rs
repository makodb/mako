//! Explicit runtime and catalog ownership for standalone C embedding.
use crate::{
    ffi::{self, SqlError},
    register, sqlite, Registration,
};
use mako_kv::runtime::RuntimeBackend;
use mako_runtime::{migration::TableAccess, node::Config};
use mako_sql::Database;
use std::{collections::BTreeSet, ffi::c_char, sync::Arc, time::Duration};

pub struct SqlRuntime {
    backend: Arc<RuntimeBackend>,
    tables: BTreeSet<u64>,
}

/// Start one Mako runtime from a JSON node configuration. Call wait_ready after
/// starting the configured peers. Opening SQLite handles reuses this runtime.
/// # Safety
/// `config` must be a live C string, `out` writable pointer storage, and `error`
/// null or writable pointer storage. Free returned handles using this library.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_runtime_open(
    config: *const c_char,
    out: *mut *mut SqlRuntime,
    error: *mut *mut SqlError,
) -> i32 {
    unsafe {
        ffi::clear(error);
    }
    if out.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    unsafe {
        *out = std::ptr::null_mut();
    }
    let result = (|| {
        let config = unsafe { ffi::string(config)? };
        let config: Config = serde_json::from_slice(config.to_bytes())
            .map_err(|e| SqlError::new(sqlite::SQLITE_MISUSE, e.to_string()))?;
        let mut tables = BTreeSet::new();
        let backend = RuntimeBackend::open_config_checked(config, |resolved| {
            tables = resolved
                .tables
                .iter()
                .filter(|table| table.access == TableAccess::Sql)
                .map(|table| table.id)
                .collect();
            Ok(())
        })
        .map_err(|e| SqlError::storage(e, None))?;
        Ok(SqlRuntime {
            backend: Arc::new(backend),
            tables,
        })
    })();
    match result {
        Ok(runtime) => {
            unsafe {
                *out = Box::into_raw(Box::new(runtime));
            }
            sqlite::SQLITE_OK
        }
        Err(failure) => unsafe { ffi::report(failure, error) },
    }
}
/// # Safety
/// `runtime` must be live. `error` must be null or writable pointer storage.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_runtime_wait_ready(
    runtime: *const SqlRuntime,
    timeout_ms: u64,
    error: *mut *mut SqlError,
) -> i32 {
    unsafe {
        ffi::clear(error);
    }
    let Some(runtime) = (unsafe { runtime.as_ref() }) else {
        return sqlite::SQLITE_MISUSE;
    };
    match runtime
        .backend
        .wait_ready(Duration::from_millis(timeout_ms))
    {
        Ok(()) => sqlite::SQLITE_OK,
        Err(failure) => unsafe { ffi::report(SqlError::storage(failure, None), error) },
    }
}
/// Release the caller's runtime reference. Catalogs, SQL handles and retained
/// errors keep their own references until they are released.
/// # Safety
/// `runtime` must be null or a live pointer returned by runtime_open, freed once.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_runtime_close(runtime: *mut SqlRuntime) {
    if !runtime.is_null() {
        drop(unsafe { Box::from_raw(runtime) });
    }
}
/// Register an exact persistent name without touching its catalog contents.
/// Use catalog_initialize explicitly when creation is intended.
/// # Safety
/// Runtime and name must be live. `namespace` must be readable for 16 bytes;
/// `out` writable pointer storage and `error` null or writable pointer storage.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_catalog_register(
    runtime: *const SqlRuntime,
    name: *const c_char,
    table: u64,
    namespace: *const u8,
    out: *mut *mut Registration,
    error: *mut *mut SqlError,
) -> i32 {
    unsafe {
        ffi::clear(error);
    }
    if out.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    unsafe {
        *out = std::ptr::null_mut();
    }
    let Some(runtime) = (unsafe { runtime.as_ref() }) else {
        return sqlite::SQLITE_MISUSE;
    };
    if namespace.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    let result = (|| {
        let name = unsafe { ffi::string(name)? };
        if !runtime.tables.contains(&table) {
            return Err(SqlError::new(
                sqlite::SQLITE_MISUSE,
                "table is not configured for SQL ownership",
            ));
        }
        let mut prefix = [0; 16];
        prefix.copy_from_slice(unsafe { std::slice::from_raw_parts(namespace, 16) });
        register(name, Database::new(runtime.backend.clone(), table, prefix))
            .map_err(|e| SqlError::storage(e, None))
    })();
    match result {
        Ok(catalog) => {
            unsafe {
                *out = Box::into_raw(Box::new(catalog));
            }
            sqlite::SQLITE_OK
        }
        Err(failure) => unsafe { ffi::report(failure, error) },
    }
}
/// Configure an exact attachment name for future opens of a registration.
/// This changes configuration only; it does not initialize or attach a catalog.
/// # Safety
/// Both catalogs and `name` must be live. `catalog` must be exclusively borrowed
/// during the call. `target` may equal `catalog`. Existing SQL connections may
/// execute concurrently. `error` must be null or writable pointer storage.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_catalog_configure_attachment(
    catalog: *mut Registration,
    name: *const c_char,
    target: *const Registration,
    error: *mut *mut SqlError,
) -> i32 {
    unsafe { ffi::clear(error) };
    let result = (|| {
        let name = unsafe { ffi::string(name)? };
        let name = name
            .to_str()
            .map_err(|_| SqlError::new(sqlite::SQLITE_MISUSE, "attachment name is not UTF-8"))?;
        // Copy before borrowing the destination mutably. A catalog may name
        // itself as an attachment without creating overlapping Rust borrows.
        let target = unsafe { target.as_ref() }
            .ok_or_else(|| SqlError::new(sqlite::SQLITE_MISUSE, "null target catalog"))?
            .database();
        let catalog = unsafe { catalog.as_mut() }
            .ok_or_else(|| SqlError::new(sqlite::SQLITE_MISUSE, "null catalog"))?;
        catalog
            .configure_attachment(name, &target)
            .map_err(|e| SqlError::new(sqlite::SQLITE_ERROR, e.to_string()))
    })();
    match result {
        Ok(()) => sqlite::SQLITE_OK,
        Err(failure) => unsafe { ffi::report(failure, error) },
    }
}
/// Initialize catalog metadata through an ordinary Mako transaction. If an
/// outcome is unknown, resolve the returned error before attempting other work.
/// # Safety
/// `catalog` must be live and `error` null or writable pointer storage.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_catalog_initialize(
    catalog: *const Registration,
    error: *mut *mut SqlError,
) -> i32 {
    unsafe {
        ffi::clear(error);
    }
    let Some(catalog) = (unsafe { catalog.as_ref() }) else {
        return sqlite::SQLITE_MISUSE;
    };
    let database = catalog.database();
    match database.initialize() {
        Ok(()) => sqlite::SQLITE_OK,
        Err(failure) => unsafe { ffi::report(SqlError::initialization(failure, database), error) },
    }
}
/// Future opens fail after unregister. Existing handles retain their catalog.
/// # Safety
/// `catalog` must be null or a live registration returned by this library, freed once.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_catalog_unregister(catalog: *mut Registration) {
    if !catalog.is_null() {
        drop(unsafe { Box::from_raw(catalog) });
    }
}

#[cfg(test)]
#[path = "../tests/support/initialization_error.rs"]
mod initialization_error_tests;
