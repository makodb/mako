//! Owned diagnostics for C callers. See include/mako_sql.h for lifetimes.
pub use crate::verified::SqlTransactionId;
use crate::{registry::OpenFailure, sqlite, verified, Context};
use mako_kv::{Error, Outcome, TransactionId};
use mako_sql::Database;
#[cfg(feature = "native")]
use std::ffi::CStr;
use std::ffi::{c_char, CString};

/// Opaque owned diagnostic. Its backend reference can outlive every SQL handle.
pub struct SqlError {
    pub(crate) code: i32,
    message: CString,
    storage: Option<Error>,
    database: Option<Box<Database>>,
}
impl SqlError {
    pub(crate) fn new(code: i32, message: impl AsRef<str>) -> Self {
        Self {
            code,
            message: CString::new(verified::escape(message.as_ref().as_bytes()))
                .expect("escaped diagnostic"),
            storage: None,
            database: None,
        }
    }
    pub(crate) fn storage(error: Error, database: Option<Database>) -> Self {
        let code = verified::primary(kind(Some(&error)));
        Self {
            storage: Some(error.clone()),
            database: database.map(Box::new),
            ..Self::new(code, error.to_string())
        }
    }
    pub(crate) fn open(error: OpenFailure) -> Self {
        Self {
            storage: error.storage,
            database: error.database.map(Box::new),
            ..Self::new(error.code, error.message)
        }
    }
    #[cfg(feature = "native")]
    pub(crate) fn initialization(error: mako_sql::OpenError, database: Database) -> Self {
        // This owned Mako diagnostic must retain the cause of a known abort;
        // its SQLite code alone cannot distinguish contention from transport loss.
        let message = match &error.storage {
            Some(storage) => format!("{}; {storage}", error.sql),
            None => error.sql.to_string(),
        };
        Self {
            storage: error.storage,
            database: Some(Box::new(database)),
            ..Self::new(error.sql.sqlite_result_code(), message)
        }
    }
}

impl From<TransactionId> for SqlTransactionId {
    fn from(id: TransactionId) -> Self {
        verified::identity(id.coordinator, id.worker, id.incarnation, id.attempt)
    }
}

/// Publish the optional diagnostic and transfer the success value to the caller.
/// # Safety
/// `out`, if non-null, must point to writable pointer storage.
pub(crate) unsafe fn finish<T>(
    result: Result<T, SqlError>,
    out: *mut *mut SqlError,
) -> (i32, Option<T>) {
    let answer = verified::complete(result.map_err(|e| (e.code, e)), !out.is_null());
    if let Some(error) = answer.error {
        unsafe { *out = Box::into_raw(Box::new(error)) };
    }
    (answer.code, answer.value)
}
/// # Safety
/// `out`, if non-null, must point to writable pointer storage. The caller owns
/// and must free any previous pointer before reusing this output slot.
pub(crate) unsafe fn clear(out: *mut *mut SqlError) {
    if !out.is_null() {
        unsafe {
            *out = std::ptr::null_mut();
        }
    }
}

/// # Safety
/// `error` must be null or a live error allocated by this library, freed once.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_free(error: *mut SqlError) {
    if !error.is_null() {
        drop(unsafe { Box::from_raw(error) });
    }
}
/// # Safety
/// `error` must be null or a live error. The result lives until that error is freed.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_message(error: *const SqlError) -> *const c_char {
    unsafe { error.as_ref() }.map_or(c"".as_ptr(), |error| error.message.as_ptr())
}
/// # Safety
/// `error` must be null or a live error allocated by this library.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_kind(error: *const SqlError) -> i32 {
    kind(unsafe { error.as_ref() }.and_then(|error| error.storage.as_ref()))
}

pub(crate) fn kind(storage: Option<&Error>) -> i32 {
    verified::error_code(storage.map(Error::kind))
}
/// # Safety
/// `error` must be null or live. `out` must be null or writable for one identity.
/// Only SQLITE_OK writes the identity; SQLITE_NOTFOUND means there is none.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_transaction(
    error: *const SqlError,
    out: *mut SqlTransactionId,
) -> i32 {
    let mut id = unsafe { error.as_ref() }
        .and_then(|error| error.storage.as_ref())
        .and_then(Error::transaction_id);
    let (code, value) = verified::take_slot(&mut id, !out.is_null());
    if let Some(id) = value {
        unsafe { *out = id.into() };
    }
    code
}
/// Transfer the last failed-open diagnostic from this thread to the caller.
/// # Safety
/// `out` must point to writable pointer storage. Free the returned error once.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_last_open_error(out: *mut *mut SqlError) -> i32 {
    unsafe { clear(out) };
    let (code, value) = crate::registry::transfer_open_failure(!out.is_null());
    if let Some(error) = value {
        unsafe { *out = Box::into_raw(Box::new(SqlError::open(error))) };
    }
    code
}
/// Copy the current storage diagnostic without altering the SQL connection.
/// # Safety
/// `db` must be null or a live SQLite handle; `out` must be writable pointer storage.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_storage_error(
    db: *const sqlite::sqlite3,
    out: *mut *mut SqlError,
) -> i32 {
    if out.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    unsafe {
        clear(out);
    }
    let Some(db) = (unsafe { db.as_ref() }) else {
        return sqlite::SQLITE_MISUSE;
    };
    let Some(context) = db.external_context::<Context>() else {
        return sqlite::SQLITE_NOTFOUND;
    };
    let (code, value) = verified::take_slot(&mut context.storage_error(), true);
    if let Some(error) = value {
        let owned = SqlError::storage(error, context.database().cloned());
        unsafe { *out = Box::into_raw(Box::new(owned)) };
    }
    code
}
/// Resolve only this diagnostic's original uncertain transaction. It does not
/// replay SQL or reactivate any failed connection. Commit=1, Abort=2.
/// # Safety
/// `error` must be live, `outcome` writable, and `failure` null or writable
/// pointer storage. Neither output may alias the input error.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_resolve(
    error: *const SqlError,
    outcome: *mut i32,
    failure: *mut *mut SqlError,
) -> i32 {
    unsafe {
        clear(failure);
    }
    if outcome.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    let Some(error) = (unsafe { error.as_ref() }) else {
        return sqlite::SQLITE_MISUSE;
    };
    let storage = error.storage.as_ref();
    let Ok((id, database)) = verified::original(
        kind(storage),
        storage.and_then(Error::transaction_id),
        error.database.as_deref(),
    ) else {
        return sqlite::SQLITE_MISUSE;
    };
    let result = database
        .resolve(id)
        .map(|o| verified::outcome(matches!(o, Outcome::Commit)))
        .map_err(|e| SqlError::storage(e, Some(database.clone())));
    let (code, decision) = unsafe { finish(result, failure) };
    if let Some(value) = decision {
        unsafe { *outcome = value };
    }
    code
}

/// # Safety
/// `value` must be null or a valid NUL-terminated C string for the returned borrow.
#[cfg(feature = "native")]
pub(crate) unsafe fn string<'a>(value: *const c_char) -> Result<&'a CStr, SqlError> {
    if value.is_null() {
        Err(SqlError::new(sqlite::SQLITE_MISUSE, "null string"))
    } else {
        Ok(unsafe { CStr::from_ptr(value) })
    }
}

#[cfg(test)]
#[path = "../tests/support/diagnostics.rs"]
mod diagnostic_tests;
