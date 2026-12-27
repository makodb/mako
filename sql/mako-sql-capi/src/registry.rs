use crate::{handle, sqlite, verified, Context};
use mako_kv::{Error, Outcome};
use mako_sql::Database;
use sqlite::external_storage::{OpenError, OpenOptions};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::sync::{Arc, Mutex, OnceLock, Weak};

static CATALOGS: Mutex<BTreeMap<Vec<u8>, Weak<Database>>> = Mutex::new(BTreeMap::new());
static INSTALLED: OnceLock<bool> = OnceLock::new();
thread_local! {
    static OPEN_FAILURE: RefCell<Option<OpenFailure>> = const { RefCell::new(None) };
}

/// Own an exact catalog name until dropped. Connections already opened from it
/// own their Mako resources independently. Registration performs no storage I/O;
/// the caller initializes the supplied catalog and configures any ATTACH names.
pub struct Registration {
    name: Vec<u8>,
    database: Arc<Database>,
}
fn same_owner(binding: &Weak<Database>, owner: &Arc<Database>) -> bool {
    binding.ptr_eq(&Arc::downgrade(owner))
}

impl Registration {
    pub fn database(&self) -> Database {
        (*self.database).clone()
    }

    /// Configure an attachment for future opens of this registration. Existing
    /// connections retain their original catalog configuration. The target must
    /// share the backend handle so both catalogs use one transaction owner.
    pub fn configure_attachment(
        &mut self,
        name: impl Into<String>,
        database: &Database,
    ) -> mako_kv::Result<()> {
        let replacement = Arc::new(self.database().with_catalog(name, database)?);
        let mut catalogs = CATALOGS.lock().expect("SQL catalog registry");
        let registered = catalogs.get_mut(&self.name).expect("live registration");
        assert!(verified::replace_binding(
            registered,
            &mut self.database,
            replacement,
            same_owner,
            Arc::downgrade,
        ));
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut catalogs = CATALOGS.lock().expect("SQL catalog registry");
        verified::withdraw(&mut *catalogs, &self.name, &self.database, same_owner);
    }
}

/// Register an initialized catalog. An occupied name cannot be rebound while
/// its registration exists. Names are bytes, case-sensitive, and contain no NUL.
/// Private and URI names are reserved for their SQLite meanings.
pub fn register(name: &CStr, database: Database) -> mako_kv::Result<Registration> {
    let name = name.to_bytes();
    if verified::reserved(name) {
        return Err(Error::invalid("private or URI catalog name is reserved"));
    }
    if !*INSTALLED
        .get_or_init(|| sqlite::external_storage::install_with_attachments(open, attach).is_ok())
    {
        return Err(Error::invalid("another SQLite open provider is installed"));
    }
    let database = Arc::new(database);
    let key = name.to_vec();
    let inserted = verified::claim(
        &mut *CATALOGS.lock().expect("SQL catalog registry"),
        key,
        &database,
        |entry| entry.upgrade().is_some(),
        Arc::downgrade,
    );
    if !inserted {
        return Err(Error::invalid("SQL catalog name is already registered"));
    }
    Ok(Registration {
        name: name.to_vec(),
        database,
    })
}

/// Diagnostics for the last failed open on this thread. A failure during SQL
/// initialization can retain an uncertain transaction even without a C handle.
/// Copy this value before another open clears the thread's diagnostic slot.
#[derive(Clone)]
pub struct OpenFailure {
    pub code: i32,
    pub message: String,
    pub storage: Option<Error>,
    pub(crate) database: Option<Database>,
}
impl OpenFailure {
    /// Resolve only the uncertain transaction captured by this failed open.
    /// This does not retry catalog initialization or open a SQL connection.
    pub fn resolve(&self) -> mako_kv::Result<Outcome> {
        let storage = self.storage.as_ref();
        let (id, authority) = verified::original(
            crate::ffi::kind(storage),
            storage.and_then(Error::transaction_id),
            self.database.as_ref(),
        )
        .map_err(|why| {
            Error::invalid(match why {
                verified::Refusal::NotUncertain => "open has no uncertain transaction",
                verified::Refusal::NoIdentity => "missing outcome identity",
                verified::Refusal::NoAuthority => "missing outcome authority",
            })
        })?;
        authority.resolve(id)
    }
}

pub fn last_open_failure() -> Option<OpenFailure> {
    OPEN_FAILURE.with(|slot| slot.borrow().clone())
}
/// Transfer the last failed-open diagnostic out of this thread's slot.
pub fn take_open_failure() -> Option<OpenFailure> {
    transfer_open_failure(true).1
}

pub(crate) fn transfer_open_failure(writable: bool) -> (i32, Option<OpenFailure>) {
    OPEN_FAILURE.with(|slot| verified::take_slot(&mut *slot.borrow_mut(), writable))
}
fn failure(error: OpenFailure) -> OpenError {
    OPEN_FAILURE.with(|slot| *slot.borrow_mut() = Some(error.clone()));
    OpenError::new(error.code, error.message.clone()).with_context(Arc::new(Context::Failed(error)))
}
fn reject(code: i32, message: &str) -> Result<sqlite::sqlite3, OpenError> {
    Err(failure(OpenFailure {
        code,
        message: message.into(),
        storage: None,
        database: None,
    }))
}
fn lookup(name: &[u8]) -> Option<Arc<Database>> {
    CATALOGS
        .lock()
        .expect("SQL catalog registry")
        .get(name)
        .and_then(Weak::upgrade)
}

fn attach(
    name: &str,
    readonly: bool,
    context: &sqlite::external_storage::AttachmentContext,
) -> Result<sqlite::external_storage::PrivateAttachment, mako_sql::LimboError> {
    let database = lookup(name.as_bytes()).ok_or_else(|| {
        mako_sql::LimboError::InvalidArgument(format!("unknown registered SQL catalog: {name}"))
    })?;
    // Keep outcome authority through failure and unregister, without holding
    // the registry lock while acquiring provider membership or reading schema.
    let authority = context.get_or_init(|| {
        Arc::new(Context::Attached(mako_sql::AttachmentOwner::new(
            (*database).clone(),
            false,
        )))
    });
    let Some(Context::Attached(owner)) = authority.downcast_ref::<Context>() else {
        return Err(mako_sql::LimboError::InvalidArgument(
            "invalid attachment owner".into(),
        ));
    };
    owner.prepare(&database, readonly)
}

fn open(name: &CStr, flags: i32, vfs: Option<&CStr>) -> Result<sqlite::sqlite3, OpenError> {
    OPEN_FAILURE.with(|slot| *slot.borrow_mut() = None);
    let diagnostic = |error: OpenError| {
        failure(OpenFailure {
            code: error.code(),
            message: error.message().to_owned(),
            storage: None,
            database: None,
        })
    };
    let options = OpenOptions::parse(name, flags, vfs).map_err(diagnostic)?;
    if let Some(handle) = options.open_private().map_err(diagnostic)? {
        return Ok(handle);
    }
    if options.vfs.is_some() {
        return reject(
            sqlite::SQLITE_CANTOPEN,
            "registered Mako catalogs do not use a SQLite VFS",
        );
    }
    let name = options.filename.as_c_str();
    // Release the registry lock before any storage call. An open that has
    // already captured the binding may finish after registration is dropped.
    let database = lookup(name.to_bytes());
    let Some(database) = database else {
        return reject(
            sqlite::SQLITE_CANTOPEN,
            "SQL catalog name is not registered",
        );
    };
    let connection = match verified::access(
        flags & sqlite::SQLITE_OPEN_READONLY != 0,
        options.flags & sqlite::SQLITE_OPEN_READONLY != 0,
    ) {
        verified::Access::ReadOnly => database.connect_readonly(),
        verified::Access::MainReadOnly => database.connect_readonly_main(),
        verified::Access::ReadWrite => database.connect(),
    };
    match connection {
        Ok(connection) => Ok(handle((*database).clone(), connection, name)),
        Err(error) => {
            let code = error.sql.sqlite_result_code();
            Err(failure(OpenFailure {
                code,
                message: error.to_string(),
                storage: error.storage,
                database: Some((*database).clone()),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_kv::{Backend, ErrorKind, MetadataRead, Session, SqlScope, TransactionId};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Uncertain {
        fail_open: bool,
        resolutions: Arc<AtomicUsize>,
    }
    const ID: TransactionId = TransactionId {
        coordinator: 0,
        worker: 2,
        incarnation: 17,
        attempt: 23,
    };
    impl Backend for Uncertain {
        fn begin(&self) -> mako_kv::Result<Box<dyn Session>> {
            panic!("an open must not start an ordinary KV session")
        }
        fn read_sql_metadata(&self, _: SqlScope, _: &[u8]) -> mako_kv::Result<MetadataRead> {
            if self.fail_open {
                Err(
                    Error::new(ErrorKind::UnknownCommit, "lost metadata read completion")
                        .with_transaction(ID),
                )
            } else {
                Ok(MetadataRead {
                    transaction: ID,
                    // Format-5 WAL header, no auto-vacuum or materialized page size.
                    // SQL session admission below fails before data is exposed.
                    value: Some(vec![5, 1, 0, 0, 0, 0, 0]),
                })
            }
        }
        fn begin_sql_scoped(&self, _: SqlScope) -> mako_kv::Result<Box<dyn Session>> {
            Err(
                Error::new(ErrorKind::UnknownCommit, "lost SQL session admission reply")
                    .with_transaction(ID),
            )
        }
        fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
            assert_eq!(id, ID);
            self.resolutions.fetch_add(1, Ordering::SeqCst);
            Ok(Outcome::Commit)
        }
    }
    fn database() -> (Database, Arc<Uncertain>) {
        let backend = Arc::new(Uncertain {
            fail_open: true,
            resolutions: Arc::new(AtomicUsize::new(0)),
        });
        (Database::new(backend.clone(), 1, [1; 16]), backend)
    }
    #[test]
    fn failed_open_retains_original_outcome_authority_after_unregister() {
        let (database, backend) = database();
        let weak = Arc::downgrade(&backend);
        let resolutions = backend.resolutions.clone();
        let registration = register(c"uncertain-catalog", database).unwrap();
        drop(backend);
        let mut handle = std::ptr::null_mut();
        let code = unsafe { sqlite::sqlite3_open(c"uncertain-catalog".as_ptr(), &mut handle) };
        assert_eq!(code, sqlite::SQLITE_IOERR);
        assert!(!handle.is_null());
        assert_eq!(
            unsafe { sqlite::sqlite3_errcode(handle) },
            sqlite::SQLITE_IOERR
        );
        assert!(unsafe { CStr::from_ptr(sqlite::sqlite3_errmsg(handle)) }
            .to_string_lossy()
            .contains("lost metadata read completion"));
        assert_eq!(
            crate::storage_error(unsafe { &*handle })
                .unwrap()
                .transaction_id(),
            Some(ID)
        );
        let failure = last_open_failure().unwrap();
        assert_eq!(failure.storage.as_ref().unwrap().transaction_id(), Some(ID));
        let mut owned = std::ptr::null_mut();
        assert_eq!(
            unsafe { crate::ffi::mako_sql_last_open_error(&mut owned) },
            sqlite::SQLITE_OK
        );
        assert_eq!(unsafe { crate::ffi::mako_sql_error_kind(owned) }, 9);
        let mut identity = crate::ffi::SqlTransactionId::from(ID);
        identity.attempt = 0;
        assert_eq!(
            unsafe { crate::ffi::mako_sql_error_transaction(owned, &mut identity) },
            sqlite::SQLITE_OK
        );
        assert_eq!(identity, ID.into());
        drop(registration);
        assert!(weak.upgrade().is_some());
        assert_eq!(failure.resolve().unwrap(), Outcome::Commit);
        assert_eq!(resolutions.load(Ordering::SeqCst), 1);
        let mut other = std::ptr::null_mut();
        assert_eq!(
            unsafe { sqlite::sqlite3_open(c"unregistered-after-uncertain".as_ptr(), &mut other) },
            sqlite::SQLITE_CANTOPEN
        );
        assert_eq!(
            unsafe { sqlite::sqlite3_close_v2(other) },
            sqlite::SQLITE_OK
        );
        drop(take_open_failure());
        // The caller's copy outlives both registration and thread-local slot.
        assert_eq!(failure.storage.as_ref().unwrap().transaction_id(), Some(ID));
        drop(failure);
        assert!(weak.upgrade().is_some());
        let mut outcome = 0;
        let mut resolution_error = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                crate::ffi::mako_sql_error_resolve(owned, &mut outcome, &mut resolution_error)
            },
            sqlite::SQLITE_OK
        );
        assert_eq!(outcome, 1);
        assert!(resolution_error.is_null());
        assert_eq!(resolutions.load(Ordering::SeqCst), 2);
        unsafe {
            crate::ffi::mako_sql_error_free(owned);
        }
        // The failed C handle remains the sole owner after both copied errors
        // and the thread-local slot are gone. Resolution never reopens it.
        assert!(weak.upgrade().is_some());
        assert_eq!(
            crate::resolve(unsafe { &*handle }, ID).unwrap(),
            Outcome::Commit
        );
        assert_eq!(resolutions.load(Ordering::SeqCst), 3);
        let mut statement = std::ptr::dangling_mut();
        assert_eq!(
            unsafe {
                sqlite::sqlite3_prepare_v2(
                    handle,
                    c"SELECT 1".as_ptr(),
                    -1,
                    &mut statement,
                    std::ptr::null_mut(),
                )
            },
            sqlite::SQLITE_MISUSE
        );
        assert!(statement.is_null());
        assert_eq!(
            unsafe { sqlite::sqlite3_errcode(handle) },
            sqlite::SQLITE_IOERR
        );
        assert_eq!(
            crate::storage_error(unsafe { &*handle })
                .unwrap()
                .transaction_id(),
            Some(ID)
        );
        let mut handle_error = std::ptr::null_mut();
        assert_eq!(
            unsafe { crate::ffi::mako_sql_storage_error(handle, &mut handle_error) },
            sqlite::SQLITE_OK
        );
        assert_eq!(unsafe { crate::ffi::mako_sql_error_kind(handle_error) }, 9);
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
        assert!(weak.upgrade().is_some());
        // An independently copied C error can also outlive the failed handle.
        assert_eq!(
            unsafe {
                crate::ffi::mako_sql_error_resolve(
                    handle_error,
                    &mut outcome,
                    &mut resolution_error,
                )
            },
            sqlite::SQLITE_OK
        );
        assert_eq!(outcome, 1);
        assert!(resolution_error.is_null());
        assert_eq!(resolutions.load(Ordering::SeqCst), 4);
        unsafe {
            crate::ffi::mako_sql_error_free(handle_error);
        }
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn occupied_names_cannot_be_rebound_and_drop_releases_only_the_name() {
        let (first, _) = database();
        let (second, _) = database();
        let registration = register(c"occupied-catalog", first).unwrap();
        assert!(register(c"occupied-catalog", second.clone()).is_err());
        assert!(register(c"", second.clone()).is_err());
        assert!(register(c":memory:", second.clone()).is_err());
        assert!(register(c"file:reserved", second.clone()).is_err());
        drop(registration);
        drop(register(c"occupied-catalog", second).unwrap());
    }
    #[test]
    fn attachment_replacement_is_atomic_and_preserves_open_snapshots() {
        let (main, backend) = database();
        let target = Database::new(backend.clone(), 1, [7; 16]);
        let other = Database::new(backend, 1, [8; 16]);
        let (foreign, _) = database();
        let name = c"verified-attachment-owner";
        let mut registration = register(name, main).unwrap();
        let snapshot = lookup(name.to_bytes()).unwrap();
        registration
            .configure_attachment("attached", &target)
            .unwrap();
        let current = lookup(name.to_bytes()).unwrap();
        assert!(!Arc::ptr_eq(&current, &snapshot));
        assert!(Arc::ptr_eq(&current, &registration.database));
        assert!((*snapshot).clone().with_catalog("attached", &other).is_ok());
        assert!((*current).clone().with_catalog("attached", &other).is_err());
        assert!(registration
            .configure_attachment("attached", &other)
            .is_err());
        assert!(registration
            .configure_attachment("foreign", &foreign)
            .is_err());
        assert!(Arc::ptr_eq(&current, &lookup(name.to_bytes()).unwrap()));
        registration
            .configure_attachment("attached", &target)
            .unwrap();
        let own = registration.database();
        registration.configure_attachment("self", &own).unwrap();
        drop(registration);
        assert!(lookup(name.to_bytes()).is_none());
        assert!((*current).clone().with_catalog("attached", &target).is_ok());
    }

    #[test]
    fn stale_registration_cannot_remove_or_replace_a_different_owner() {
        let key = vec![0xfe, 0xff];
        let mut registry = BTreeMap::new();
        let mut old = Arc::new(database().0);
        let current = Arc::new(database().0);
        let expired = Arc::downgrade(&Arc::new(database().0));
        registry.insert(key.clone(), expired);
        assert!(verified::claim(
            &mut registry,
            key.clone(),
            &current,
            |w| w.upgrade().is_some(),
            Arc::downgrade,
        ));
        assert!(!verified::withdraw(&mut registry, &key, &old, same_owner));
        let before = old.clone();
        assert!(!verified::replace_binding(
            registry.get_mut(&key).unwrap(),
            &mut old,
            Arc::new(database().0),
            same_owner,
            Arc::downgrade,
        ));
        assert!(Arc::ptr_eq(&old, &before));
        assert!(same_owner(&registry[&key], &current));
        assert!(verified::withdraw(
            &mut registry,
            &key,
            &current,
            same_owner
        ));
        assert!(registry.is_empty());
    }

    #[test]
    fn invalid_flags_and_unknown_names_never_reach_storage() {
        let (database, backend) = database();
        let _registration = register(c"flag-catalog", database).unwrap();
        let mut handle = std::ptr::null_mut();
        for flags in [
            0,
            sqlite::SQLITE_OPEN_READONLY | sqlite::SQLITE_OPEN_READWRITE,
            sqlite::SQLITE_OPEN_READONLY | sqlite::SQLITE_OPEN_CREATE,
        ] {
            assert_eq!(
                unsafe {
                    sqlite::sqlite3_open_v2(
                        c"flag-catalog".as_ptr(),
                        &mut handle,
                        flags,
                        std::ptr::null(),
                    )
                },
                sqlite::SQLITE_MISUSE
            );
            assert!(!handle.is_null());
            assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
            assert!(last_open_failure().unwrap().storage.is_none());
        }
        assert_eq!(
            unsafe { sqlite::sqlite3_open(c"missing-catalog".as_ptr(), &mut handle) },
            sqlite::SQLITE_CANTOPEN
        );
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
        assert_eq!(backend.resolutions.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn uncertain_prepare_sets_public_c_error_and_keeps_the_failure_fence() {
        let backend = Arc::new(Uncertain {
            fail_open: false,
            resolutions: Arc::new(AtomicUsize::new(0)),
        });
        let registration = register(
            c"uncertain-prepare",
            Database::new(backend.clone(), 1, [2; 16]),
        )
        .unwrap();
        let mut db = std::ptr::null_mut();
        unsafe {
            assert_eq!(
                sqlite::sqlite3_open(c"uncertain-prepare".as_ptr(), &mut db),
                sqlite::SQLITE_OK
            );
            assert!(!db.is_null());
            let mut statement = std::ptr::null_mut();
            let code = sqlite::sqlite3_prepare_v2(
                db,
                c"SELECT * FROM t".as_ptr(),
                -1,
                &mut statement,
                std::ptr::null_mut(),
            );
            let error = crate::storage_error(&*db).unwrap();
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert_eq!(error.transaction_id(), Some(ID));
            assert!(statement.is_null());
            // Record the actual SQLite handle error before resolution and close.
            let handle_code = sqlite::sqlite3_errcode(db);
            assert!(CStr::from_ptr(sqlite::sqlite3_errmsg(db))
                .to_string_lossy()
                .contains("lost SQL session admission reply"));
            assert_eq!(crate::resolve(&*db, ID).unwrap(), Outcome::Commit);
            let fenced_code = sqlite::sqlite3_prepare_v2(
                db,
                c"SELECT 1".as_ptr(),
                -1,
                &mut statement,
                std::ptr::null_mut(),
            );
            assert!(statement.is_null());
            assert_eq!(
                crate::storage_error(&*db).unwrap().transaction_id(),
                Some(ID)
            );
            assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
            drop(registration);
            assert_eq!(backend.resolutions.load(Ordering::SeqCst), 1);
            assert_eq!(
                (code, handle_code, fenced_code),
                (
                    sqlite::SQLITE_IOERR,
                    sqlite::SQLITE_IOERR,
                    sqlite::SQLITE_IOERR
                )
            );
        }
    }
}
