//! Adapter contract. The facade tests use an in-memory implementation; production
//! delegates to the existing distributed coordinator, never a local engine txn.
use crate::{Outcome, Result, TransactionId, WriteOptions};
pub use mako_kv::Session;

pub trait Backend: Send + Sync {
    fn replica_status(&self) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica status unavailable"))
    }
    fn check_authority(&self, _: std::time::Duration) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica authority unavailable"))
    }
    fn change_membership(
        &self,
        _: u64,
        _: u64,
        _: crate::MembershipChange,
        _: std::time::Duration,
    ) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica membership unavailable"))
    }
    /// Authority and recovery are ready. Occupied transaction lanes may still
    /// return Busy. A replicated follower can stay open while this is false.
    fn ready(&self) -> bool {
        true
    }
    /// Capture a relaxed HLC and routing generation without retaining a lane.
    /// A later read must recheck authority and reject a changed generation.
    fn snapshot(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        Err(crate::Error::unsupported("snapshots unavailable"))
    }
    fn property_int_value(&self, _name: &str) -> Result<Option<u64>> {
        Err(crate::Error::unsupported("storage properties unavailable"))
    }
    fn column_families(&self) -> Vec<(String, u64)>;
    fn validate_write(&self, options: &WriteOptions) -> Result<()>;
    /// Either return one exclusively owned attempt or fail without starting work.
    fn begin(&self) -> Result<Box<dyn Session>>;
    /// Resolve the saved decision and finish every participant before success.
    fn resolve(&self, id: TransactionId) -> Result<Outcome>;
}
