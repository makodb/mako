//! Rocks-compatible observation watch over the shared embedded runtime.
use crate::{Error, Result};
pub use mako_kv::{MembershipChange, ReplicaPeer, ReplicaStatus, ReplicationOptions};
use std::time::Duration;

/// A bounded, caller-driven watch. No observer thread or unbounded event queue.
/// Intermediate states may coalesce. Observations never authorize a write.
pub struct ReplicaWatch<'a> {
    pub(crate) db: &'a crate::DB,
    pub(crate) last: ReplicaStatus,
}
impl ReplicaWatch<'_> {
    pub fn current(&self) -> &ReplicaStatus {
        &self.last
    }
    pub fn wait_for_change(&mut self, timeout: Duration) -> Result<Option<ReplicaStatus>> {
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::invalid("replica watch deadline overflow"))?;
        loop {
            let next = self.db.replica_status()?;
            if next != self.last {
                self.last = next.clone();
                return Ok(Some(next));
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }
}
