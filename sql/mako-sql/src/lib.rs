//! Experimental SQLite SQL processing over Mako transactional storage.
//! The SQL frontend is pinned and patched Turso; Mako owns durable data and
//! transaction decisions. No Turso database or WAL file stores user rows.
#![forbid(unsafe_code)]

mod cursor;
mod integrity;
mod kv;
mod record;
mod session;
mod sqlite;

pub use mako_sql_storage::JournalPolicy;
pub use session::{Connection, Database, OpenError};
pub use turso_core::{LimboError, Numeric, Statement, StepResult, Value};
