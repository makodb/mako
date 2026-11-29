//! Adapter contract. The facade tests use an in-memory implementation; production
//! delegates to the existing distributed coordinator, never a local engine txn.
use crate::{Outcome, Result, TransactionId, WriteOptions};
pub use mako_kv::Session;

pub trait Backend: Send + Sync {
    /// Authority and recovery are ready. Occupied transaction lanes may still
    /// return Busy. A replicated follower can stay open while this is false.
    fn ready(&self) -> bool {
        true
    }
    fn column_families(&self) -> Vec<(String, u64)>;
    fn validate_write(&self, options: &WriteOptions) -> Result<()>;
    /// Either return one exclusively owned attempt or fail without starting work.
    fn begin(&self) -> Result<Box<dyn Session>>;
    /// Resolve the saved decision and finish every participant before success.
    fn resolve(&self, id: TransactionId) -> Result<Outcome>;
}
