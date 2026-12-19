//! Per-collection notification for awaitData. Subscribe before opening the
//! read snapshot. A commit after subscription advances the epoch, including
//! one between the end of the scan and the first condvar wait.
use super::{Error, Result};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

type Id = [u8; 12];

#[derive(Default)]
pub(super) struct Registry(Mutex<HashMap<Id, Arc<Signal>>>);

#[derive(Default)]
struct Signal {
    epoch: Mutex<u64>,
    changed: Condvar,
}

pub(crate) struct Subscription<'a> {
    registry: &'a Registry,
    id: Id,
    signal: Arc<Signal>,
    seen: u64,
}

impl Registry {
    pub(super) fn subscribe(&self, id: Id) -> Subscription<'_> {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let signal = Arc::clone(entries.entry(id).or_default());
        let seen = *signal.epoch.lock().unwrap_or_else(|e| e.into_inner());
        Subscription {
            registry: self,
            id,
            signal,
            seen,
        }
    }

    pub(super) fn committed(&self, changes: &BTreeSet<Id>, catalog_change: bool) {
        if changes.is_empty() && !catalog_change {
            return;
        }
        let entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (id, signal) in entries.iter() {
            if catalog_change || changes.contains(id) {
                let mut epoch = signal.epoch.lock().unwrap_or_else(|e| e.into_inner());
                *epoch = epoch.wrapping_add(1);
                signal.changed.notify_all();
            }
        }
    }
}

impl Subscription<'_> {
    pub(crate) fn wait(&mut self, until: Instant) -> Result<bool> {
        let poisoned = |_| Error::new(1, "InternalError", "capped notification lock poisoned");
        let mut epoch = self.signal.epoch.lock().map_err(poisoned)?;
        loop {
            crate::session_cache::check_interrupt()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            if self.seen != *epoch {
                self.seen = *epoch;
                return Ok(true);
            }
            // Operation, session and cursor kills do not write the collection.
            // Check those flags even when there are no commits.
            epoch = self
                .signal
                .changed
                .wait_timeout(epoch, left.min(Duration::from_millis(20)))
                .map_err(|_| Error::new(1, "InternalError", "capped notification wait poisoned"))?
                .0;
        }
    }
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        let mut entries = self.registry.0.lock().unwrap_or_else(|e| e.into_inner());
        // Only the registry and subscriptions hold references.
        if Arc::strong_count(&self.signal) == 2 {
            entries.remove(&self.id);
        }
    }
}

impl super::Store {
    pub(crate) fn subscribe_capped(&self, id: Id) -> Subscription<'_> {
        self.capped_events.subscribe(id)
    }
}
