//! Owned diagnostics for C callers. See include/mako_sql.h for lifetimes.
use crate::{registry::OpenFailure, sqlite, Context};
use mako_kv::{Error, ErrorKind, Outcome, TransactionId};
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
            message: CString::new(message.as_ref().replace('\0', "\\0"))
                .expect("escaped diagnostic"),
            storage: None,
            database: None,
        }
    }
    pub(crate) fn storage(error: Error, database: Option<Database>) -> Self {
        let code = match error.kind() {
            ErrorKind::Busy | ErrorKind::TryAgain => sqlite::SQLITE_BUSY,
            ErrorKind::InvalidArgument | ErrorKind::NotSupported => sqlite::SQLITE_ERROR,
            ErrorKind::Corruption => sqlite::SQLITE_CORRUPT,
            _ => sqlite::SQLITE_IOERR,
        };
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

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SqlTransactionId {
    pub coordinator: u32,
    pub worker: u32,
    pub incarnation: u64,
    pub attempt: u64,
}
impl From<TransactionId> for SqlTransactionId {
    fn from(id: TransactionId) -> Self {
        Self {
            coordinator: id.coordinator,
            worker: id.worker,
            incarnation: id.incarnation,
            attempt: id.attempt,
        }
    }
}

/// Write an optional owned error and return its SQLite primary result code.
/// # Safety
/// `out`, if non-null, must point to writable pointer storage.
pub(crate) unsafe fn report(error: SqlError, out: *mut *mut SqlError) -> i32 {
    let code = error.code;
    if !out.is_null() {
        unsafe {
            *out = Box::into_raw(Box::new(error));
        }
    }
    code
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
    let Some(error) = (unsafe { error.as_ref() }).and_then(|error| error.storage.as_ref()) else {
        return 0;
    };
    match error.kind() {
        ErrorKind::Busy => 1,
        ErrorKind::TryAgain => 2,
        ErrorKind::InvalidArgument => 3,
        ErrorKind::NotSupported => 4,
        ErrorKind::IOError => 5,
        ErrorKind::Corruption => 6,
        ErrorKind::Aborted => 7,
        ErrorKind::Incomplete => 8,
        ErrorKind::UnknownCommit => 9,
        ErrorKind::CommittedFailure => 10,
    }
}
/// # Safety
/// `error` must be null or live. `out` must be null or writable for one identity.
/// Only SQLITE_OK writes the identity; SQLITE_NOTFOUND means there is none.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_error_transaction(
    error: *const SqlError,
    out: *mut SqlTransactionId,
) -> i32 {
    if out.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    let Some(id) = (unsafe { error.as_ref() })
        .and_then(|error| error.storage.as_ref())
        .and_then(Error::transaction_id)
    else {
        return sqlite::SQLITE_NOTFOUND;
    };
    unsafe {
        *out = id.into();
    }
    sqlite::SQLITE_OK
}
/// Transfer the last failed-open diagnostic from this thread to the caller.
/// # Safety
/// `out` must point to writable pointer storage. Free the returned error once.
#[no_mangle]
pub unsafe extern "C" fn mako_sql_last_open_error(out: *mut *mut SqlError) -> i32 {
    if out.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    unsafe {
        clear(out);
    }
    let Some(error) = crate::take_open_failure() else {
        return sqlite::SQLITE_NOTFOUND;
    };
    unsafe {
        *out = Box::into_raw(Box::new(SqlError::open(error)));
    }
    sqlite::SQLITE_OK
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
    let Some(error) = context.storage_error() else {
        return sqlite::SQLITE_NOTFOUND;
    };
    unsafe {
        *out = Box::into_raw(Box::new(SqlError::storage(
            error,
            context.database().cloned(),
        )));
    }
    sqlite::SQLITE_OK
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
    let Some(storage) = error
        .storage
        .as_ref()
        .filter(|e| e.kind() == ErrorKind::UnknownCommit)
    else {
        return sqlite::SQLITE_MISUSE;
    };
    let (Some(id), Some(database)) = (storage.transaction_id(), error.database.as_ref()) else {
        return sqlite::SQLITE_MISUSE;
    };
    match database.resolve(id) {
        Ok(result) => {
            unsafe {
                *outcome = match result {
                    Outcome::Commit => 1,
                    Outcome::Abort => 2,
                };
            }
            sqlite::SQLITE_OK
        }
        Err(error) => unsafe {
            report(
                SqlError::storage(error, Some(database.as_ref().clone())),
                failure,
            )
        },
    }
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
