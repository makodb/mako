//! Exercise the unsafe adapters around the production verification target.
use super::*;
use mako_kv::{Backend, ErrorKind, Session};
use std::ffi::CStr;
use std::ptr::{dangling_mut, null, null_mut};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const ID: TransactionId = TransactionId {
    coordinator: u32::MAX,
    worker: 0x9382_6172,
    incarnation: 0x8102_0304_0506_0708,
    attempt: u64::MAX,
};

struct ResolveOnly(AtomicUsize);

impl Backend for ResolveOnly {
    fn begin(&self) -> mako_kv::Result<Box<dyn Session>> {
        panic!("diagnostic resolution must not start a transaction")
    }

    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        assert_eq!(id, ID);
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => Err(Error::new(ErrorKind::UnknownCommit, "still pending").with_transaction(ID)),
            1 => Ok(Outcome::Abort),
            _ => panic!("unexpected extra request"),
        }
    }
}

#[test]
fn all_storage_kinds_keep_distinct_diagnostics() {
    use ErrorKind::*;
    let cases = [
        (Busy, 1, sqlite::SQLITE_BUSY),
        (TryAgain, 2, sqlite::SQLITE_BUSY),
        (InvalidArgument, 3, sqlite::SQLITE_ERROR),
        (NotSupported, 4, sqlite::SQLITE_ERROR),
        (IOError, 5, sqlite::SQLITE_IOERR),
        (Corruption, 6, sqlite::SQLITE_CORRUPT),
        (Aborted, 7, sqlite::SQLITE_IOERR),
        (Incomplete, 8, sqlite::SQLITE_IOERR),
        (UnknownCommit, 9, sqlite::SQLITE_IOERR),
        (CommittedFailure, 10, sqlite::SQLITE_IOERR),
    ];
    for (kind, expected, code) in cases {
        let d = SqlError::storage(Error::new(kind, "diagnostic"), None);
        assert_eq!(d.code, code);
        let mut outcome = 54;
        let mut failure = dangling_mut();
        let mut id = SqlTransactionId::from(ID);
        unsafe {
            assert_eq!(mako_sql_error_kind(&d), expected);
            assert_eq!(
                mako_sql_error_transaction(&d, &mut id),
                sqlite::SQLITE_NOTFOUND
            );
            assert_eq!(id, SqlTransactionId::from(ID));
            assert_eq!(
                mako_sql_error_resolve(&d, &mut outcome, &mut failure),
                sqlite::SQLITE_MISUSE
            );
        }
        assert_eq!(outcome, 54);
        assert!(failure.is_null());
    }
}

#[test]
fn transfer_retains_identity_and_abort_authority() {
    let backend = Arc::new(ResolveOnly(AtomicUsize::new(0)));
    let weak = Arc::downgrade(&backend);
    let database = Database::new(backend.clone(), 1, [4; 16]);
    let make = |kind| Error::new(kind, "lost reply").with_transaction(ID);
    let committed = SqlError::storage(make(ErrorKind::CommittedFailure), Some(database.clone()));
    let uncertain = SqlError::storage(make(ErrorKind::UnknownCommit), Some(database));
    drop(backend);
    let mut outcome = 70;
    let mut failure = dangling_mut();
    unsafe {
        assert_eq!(
            mako_sql_error_resolve(&committed, &mut outcome, &mut failure),
            sqlite::SQLITE_MISUSE
        );
        assert_eq!(outcome, 70);
        assert!(failure.is_null());
        drop(committed);
        assert_eq!(
            mako_sql_error_resolve(&uncertain, null_mut(), &mut failure),
            sqlite::SQLITE_MISUSE
        );
        assert_eq!(
            mako_sql_error_resolve(&uncertain, &mut outcome, &mut failure),
            sqlite::SQLITE_IOERR
        );
        assert_eq!(outcome, 70);
        assert!(!failure.is_null());
        drop(uncertain);
        assert_eq!(mako_sql_error_kind(failure), 9);
        let mut id = SqlTransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 0,
            attempt: 0,
        };
        assert_eq!(
            mako_sql_error_transaction(failure, &mut id),
            sqlite::SQLITE_OK
        );
        assert_eq!(
            (id.coordinator, id.worker, id.incarnation, id.attempt),
            (ID.coordinator, ID.worker, ID.incarnation, ID.attempt)
        );
        assert_eq!(
            mako_sql_error_resolve(failure, &mut outcome, null_mut()),
            sqlite::SQLITE_OK
        );
        assert_eq!(outcome, 2);
        mako_sql_error_free(failure);
    }
    assert!(weak.upgrade().is_none());
}

#[test]
fn nullable_outputs_preserve_thread_slot_and_escape_embedded_nul() {
    let d = SqlError::new(sqlite::SQLITE_ERROR, "ع\0中\0");
    unsafe {
        assert_eq!(
            CStr::from_ptr(mako_sql_error_message(&d)).to_bytes(),
            "ع\\0中\\0".as_bytes()
        );
        assert!(CStr::from_ptr(mako_sql_error_message(null())).is_empty());
        assert_eq!(mako_sql_error_kind(null()), 0);
        mako_sql_error_free(null_mut());
    }
    let backend = Arc::new(ResolveOnly(AtomicUsize::new(0)));
    let _catalog = crate::register(
        c"diagnostic-adapter-probe",
        Database::new(backend, 1, [4; 16]),
    )
    .unwrap();
    let mut db = null_mut();
    let mut out = dangling_mut();
    unsafe {
        assert_eq!(
            sqlite::sqlite3_open(c"missing-diagnostic-adapter".as_ptr(), &mut db),
            sqlite::SQLITE_CANTOPEN
        );
        assert_eq!(mako_sql_last_open_error(null_mut()), sqlite::SQLITE_MISUSE);
        assert_eq!(mako_sql_last_open_error(&mut out), sqlite::SQLITE_OK);
        assert!(!out.is_null());
        mako_sql_error_free(out);
        assert_eq!(mako_sql_last_open_error(&mut out), sqlite::SQLITE_NOTFOUND);
        assert!(out.is_null());
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
    }
}
