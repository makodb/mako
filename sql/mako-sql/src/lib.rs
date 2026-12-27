//! Experimental SQLite SQL processing over Mako transactional storage.
//! The SQL frontend is pinned and patched Turso; Mako owns durable data and
//! transaction decisions. No Turso database or WAL file stores user rows.
#![forbid(unsafe_code)]

#[cfg(all(test, feature = "test-hooks"))]
extern crate self as mako_sql;

mod cursor;
mod integrity;
mod kv;
mod record;
mod session;
mod sqlite;
mod verified;

pub use mako_sql_storage::JournalPolicy;
pub use session::{AttachmentOwner, Connection, Database, OpenError};
pub use turso_core::{LimboError, Numeric, Statement, StepResult, Value};

#[cfg(all(test, feature = "test-hooks"))]
#[test]
fn child_node() {
    session::cursor_tests::support::child_node();
}

#[cfg(all(test, feature = "test-hooks"))]
#[test]
fn distributed_sql_child() {
    session::cursor_tests::distributed::child();
}
