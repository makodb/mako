use super::*;
use crate::ffi::{
    mako_sql_error_free, mako_sql_error_kind, mako_sql_error_message, mako_sql_error_transaction,
    SqlTransactionId,
};
use mako_kv::{Backend, Error, ErrorKind, Outcome, Session, SqlScope, TransactionId};
use std::ffi::CStr;
use std::sync::atomic::{AtomicUsize, Ordering};

const ID: TransactionId = TransactionId {
    coordinator: 0,
    worker: 2,
    incarnation: 17,
    attempt: 23,
};
const CAUSE: &str = "transaction aborted by coordinator: Transport: lost prepare acknowledgement";

struct Refusal {
    kind: ErrorKind,
    calls: Arc<AtomicUsize>,
}
impl Backend for Refusal {
    fn begin(&self) -> mako_kv::Result<Box<dyn Session>> {
        panic!("initialization must use scoped SQL admission")
    }
    fn begin_sql_scoped(&self, _: SqlScope) -> mako_kv::Result<Box<dyn Session>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Error::new(self.kind, CAUSE).with_transaction(ID))
    }
    fn resolve(&self, _: TransactionId) -> mako_kv::Result<Outcome> {
        panic!("reporting a known refusal must not resolve or replay it")
    }
}

#[test]
fn initialization_failure_retains_storage_cause() {
    for (kind, expected_kind) in [(ErrorKind::Busy, 1), (ErrorKind::TryAgain, 2)] {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend = Arc::new(Refusal {
            kind,
            calls: calls.clone(),
        });
        let weak = Arc::downgrade(&backend);
        let database = Database::new(backend.clone(), 1, [43; 16]);
        let registration = register(c"initialization-cause", database).unwrap();
        let mut error = std::ptr::null_mut();
        let code = unsafe { mako_sql_catalog_initialize(&registration, &mut error) };
        assert_eq!(code, sqlite::SQLITE_BUSY);
        assert!(!error.is_null());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(registration);
        drop(backend);
        assert!(weak.upgrade().is_some());
        let message = unsafe { CStr::from_ptr(mako_sql_error_message(error)) }
            .to_string_lossy()
            .into_owned();
        let actual_kind = unsafe { mako_sql_error_kind(error) };
        let mut identity = SqlTransactionId::from(ID);
        identity.attempt = 0;
        let identity_code = unsafe { mako_sql_error_transaction(error, &mut identity) };
        unsafe { mako_sql_error_free(error) };
        assert!(weak.upgrade().is_none());
        assert_eq!(actual_kind, expected_kind);
        assert_eq!(identity_code, sqlite::SQLITE_OK);
        assert_eq!(identity, ID.into());
        assert!(message.contains(CAUSE), "storage cause missing: {message}");
        assert!(
            message.contains("Database is busy"),
            "SQL diagnostic missing: {message}"
        );
    }
}
