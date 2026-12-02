//! SQLite C handles backed by caller-owned Mako catalogs.
//!
//! Register an initialized `mako_sql::Database` before `sqlite3_open`. A
//! registration controls future opens; existing handles and their statements
//! retain the catalog after unregistering. Persistent opens never create a
//! runtime, use the RocksDB facade, or fall back to a local SQLite file.
//!
//! This initial binding accepts exact registered names. URI/private opens and
//! SQLite's failed-open handle behavior remain pending compatibility work.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod ffi;
mod registry;
#[cfg(feature = "native")]
pub mod runtime;
pub use registry::{last_open_failure, register, take_open_failure, OpenFailure, Registration};
pub use turso_sqlite3 as sqlite;

use mako_kv::{Error, Outcome, TransactionId};
use mako_sql::{Connection, Database};
use std::sync::Arc;

struct Context {
    connection: Connection,
    database: Database,
}

/// Read the storage error independently of SQLite's primary result code.
/// In particular, UnknownCommit must never be treated as permission to repeat
/// the SQL operation. Its original transaction identity must be resolved.
pub fn storage_error(handle: &sqlite::sqlite3) -> Option<Error> {
    handle
        .external_context::<Context>()?
        .connection
        .last_storage_error()
}

/// Resolve an original transaction through the same Mako backend. Resolution
/// does not make a failed SQL connection usable or replay its SQL statements.
pub fn resolve(handle: &sqlite::sqlite3, id: TransactionId) -> mako_kv::Result<Outcome> {
    let context = handle
        .external_context::<Context>()
        .ok_or_else(|| Error::invalid("SQLite handle has no Mako catalog"))?;
    context.database.resolve(id)
}

fn handle(database: Database, connection: Connection, name: &std::ffi::CStr) -> sqlite::sqlite3 {
    let frontend = connection.frontend().clone();
    sqlite::sqlite3::new(
        frontend.db.io.clone(),
        frontend.db.clone(),
        frontend,
        name.to_owned(),
    )
    .with_external_context(Arc::new(Context {
        connection,
        database,
    }))
}
