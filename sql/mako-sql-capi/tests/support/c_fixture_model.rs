//! Register the production C API against the shared KV model for C fixtures.
#![deny(unsafe_op_in_unsafe_fn)]
#[path = "../../../../crates/mako-kv/tests/support/memory_backend.rs"]
mod memory_backend;

use mako_sql::Database;
use mako_sql_capi::{register, sqlite, Registration};
use memory_backend::MemoryBackend;
use std::{
    ffi::{c_char, CStr, CString},
    sync::{Arc, Mutex},
};

static FIXTURE: Mutex<Option<Fixture>> = Mutex::new(None);
struct Fixture {
    backend: Arc<MemoryBackend>,
    catalogs: Vec<(CString, Registration)>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            backend: Arc::new(MemoryBackend::new([1])),
            catalogs: Vec::new(),
        }
    }
    fn register(&mut self, name: &CStr, namespace: [u8; 16]) -> Result<(), String> {
        let text = name.to_str().map_err(|error| error.to_string())?;
        let database = Database::new(self.backend.clone(), 1, namespace);
        database.initialize().map_err(|error| error.to_string())?;
        let mut registration =
            register(name, database.clone()).map_err(|error| error.to_string())?;
        for (other_name, other) in &mut self.catalogs {
            registration
                .configure_attachment(other_name.to_str().unwrap(), &other.database())
                .map_err(|error| error.to_string())?;
            other
                .configure_attachment(text, &database)
                .map_err(|error| error.to_string())?;
        }
        self.catalogs.push((name.to_owned(), registration));
        Ok(())
    }
}

/// Create an isolated catalog and configure attachment names for future opens.
///
/// # Safety
/// `name` must be a terminated C string and `namespace` must point to 16 bytes.
#[no_mangle]
pub unsafe extern "C" fn mako_fixture_model_register(
    name: *const c_char,
    namespace: *const u8,
) -> i32 {
    if name.is_null() || namespace.is_null() {
        return sqlite::SQLITE_MISUSE;
    }
    let name = unsafe { CStr::from_ptr(name) };
    let namespace: [u8; 16] = unsafe { std::slice::from_raw_parts(namespace, 16) }
        .try_into()
        .unwrap();
    let result = FIXTURE
        .lock()
        .unwrap()
        .get_or_insert_with(Fixture::new)
        .register(name, namespace);
    match result {
        Ok(()) => sqlite::SQLITE_OK,
        Err(error) => {
            eprintln!("KV model fixture setup failed: {error}");
            sqlite::SQLITE_ERROR
        }
    }
}

/// Remove registrations and reject any use of an unavailable model contract.
#[no_mangle]
pub extern "C" fn mako_fixture_model_close() -> i32 {
    let fixture = FIXTURE.lock().unwrap().take();
    let Some(fixture) = fixture else {
        return sqlite::SQLITE_OK;
    };
    let unavailable = fixture.backend.unavailable_contracts();
    if unavailable.is_empty() {
        sqlite::SQLITE_OK
    } else {
        eprintln!("KV model contracts unavailable: {unavailable:?}");
        sqlite::SQLITE_ERROR
    }
}
