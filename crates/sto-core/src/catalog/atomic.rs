//! Publication of an already validated native atomic batch. The borrowed row
//! list is the adapter's existing install plan, not another mutation owner.
use super::{Error, Registry, MAX_SCOPES};

/// Matches the native RocksDB operation budget, including coalesced decisions.
pub const MAX_BATCH_ROWS: usize = 100_000;

#[derive(Debug, Eq, PartialEq)]
pub enum BatchError<E> {
    Registry(Error),
    Apply(E),
}
impl<E> From<Error> for BatchError<E> {
    fn from(error: Error) -> Self {
        Self::Registry(error)
    }
}

impl Registry {
    /// Publish an atomic native batch and its catalog counters together.
    ///
    /// `rows` must list exactly the versions that will become visible, including
    /// repeated keys in coalesced decisions. Omit idempotent replays and effects
    /// that leave the physical current version unchanged. Values remain owned
    /// by the adapter. This method borrows keys and allocates no row metadata,
    /// so application cannot exhaust a second writer registry after a decision.
    ///
    /// `apply` must atomically install those versions and update native metadata.
    /// It runs under the catalog mutex: neither callback may call this registry,
    /// access its pins/writers, or drop their last owners. Adapters acquire any
    /// native batch gate before calling this method, using the same lock order
    /// for capture and validation. Register the pin before physical capture.
    ///
    /// Preflight errors leave counters unchanged and never invoke `apply`.
    /// An application error or panic permanently fences all existing pins.
    /// Prepared row locks keep their separate `ExternalWriter` reservations
    /// until confirmed physical release. Such reservations do not publish again.
    pub fn publish_atomic<T, R, E>(
        &self,
        rows: &[T],
        key: impl Fn(&T) -> (u64, &[u8]),
        apply: impl FnOnce() -> std::result::Result<R, E>,
    ) -> std::result::Result<R, BatchError<E>> {
        if rows.len() > MAX_BATCH_ROWS {
            return Err(Error::Capacity.into());
        }
        let mut state = self.0.lock()?;
        let mut deltas = [0u64; MAX_SCOPES];
        for row in rows {
            let (table, bytes) = key(row);
            if bytes.len() > crate::limits::MAX_KEY {
                return Err(Error::Capacity.into());
            }
            for (entry, delta) in state.scopes.values().zip(&mut deltas) {
                if entry.scope.contains(table, bytes) {
                    *delta += 1;
                }
            }
        }
        for (entry, delta) in state.scopes.values().zip(deltas) {
            // Retain the credits already reserved by native row writers.
            entry
                .generation
                .checked_add(delta)
                .and_then(|n| n.checked_add(entry.writers))
                .ok_or(Error::Capacity)?;
        }
        let result = match apply() {
            Ok(result) => result,
            Err(error) => {
                state.fenced = true;
                return Err(BatchError::Apply(error));
            }
        };
        for (entry, delta) in state.scopes.values_mut().zip(deltas) {
            entry.generation += delta;
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "../catalog_atomic_tests.rs"]
mod tests;
