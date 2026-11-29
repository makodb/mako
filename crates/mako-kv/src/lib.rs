//! Shared client transactions over Mako's distributed coordinator.
//!
//! This contract preserves the existing Rocks adapter's OCC behavior. Reads
//! record dependencies; commit performs global write-lock acquisition, read
//! validation and durable 2PC. It does not yet promise an opaque snapshot before
//! commit. SQL result delivery requires the separate read-consistency work.
#![forbid(unsafe_code)]

mod error;
#[cfg(feature = "rocksdb-engine")]
pub mod runtime;

pub use error::{Error, ErrorKind, Result};
pub use sto_core::protocol::journal::{Outcome, TransactionId};
pub use sto_core::protocol::wire::{Bound, Row};

/// Shared coordinator resources. Connecting a client must not bypass the
/// distributed transaction path or open a second engine transaction.
pub trait Backend: Send + Sync {
    /// Authority and recovery are ready. Occupied lanes can still return Busy.
    fn ready(&self) -> bool {
        true
    }
    /// Return one exclusively owned attempt, or fail without starting work.
    fn begin(&self) -> Result<Box<dyn Session>>;
    /// Resolve the saved decision and finish every participant before success.
    fn resolve(&self, id: TransactionId) -> Result<Outcome>;
}

/// Methods record read/range dependencies and see their own writes. Commit must
/// use global write-lock acquisition followed by read validation and durable 2PC.
/// A failed/uncertain cleanup retains protection and prevents stream reuse.
pub trait Session: Send {
    fn id(&self) -> TransactionId;
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()>;
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()>;
    /// Return at most limit rows in the requested order. Callers may request
    /// one extra row to detect truncation. This is not a continuation cursor.
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>>;
    fn commit(self: Box<Self>) -> Result<()>;
    fn rollback(self: Box<Self>) -> Result<()>;
}
