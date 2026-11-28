//! Bounded admission and local diagnostics for the manager control worker.
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
pub(super) const CAPACITY: usize = 64;
pub(super) struct Operations {
    pub accepting: AtomicBool,
    pub worker_alive: AtomicBool,
    pub queued: AtomicUsize,
    pub active: AtomicUsize,
    pub accepted: AtomicU64,
    pub rejected: AtomicU64,
    pub completed: AtomicU64,
    pub failed: AtomicU64,
}
impl Default for Operations {
    fn default() -> Self {
        Self {
            accepting: AtomicBool::new(true),
            worker_alive: AtomicBool::new(true),
            queued: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            accepted: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        }
    }
}
impl Operations {
    pub fn stop(&self) {
        self.accepting.store(false, Ordering::Release);
    }
    pub fn accepting(&self) -> bool {
        self.accepting.load(Ordering::Acquire)
    }
    pub fn snapshot(&self, cluster: &str) -> super::inspection::Metrics {
        super::inspection::Metrics {
            api_version: 1,
            cluster: cluster.into(),
            accepting: self.accepting(),
            worker_alive: self.worker_alive.load(Ordering::Acquire),
            queue_capacity: CAPACITY as u64,
            queued: self.queued.load(Ordering::Relaxed) as u64,
            active: self.active.load(Ordering::Relaxed) as u64,
            accepted: self.accepted.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            completed: self.completed.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            test_hooks: cfg!(feature = "test-hooks"),
        }
    }
}
pub(super) struct Worker<'a>(pub &'a Operations);
impl Drop for Worker<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.failed.fetch_add(1, Ordering::Relaxed);
        }
        self.0.active.store(0, Ordering::Release);
        self.0.stop();
        self.0.worker_alive.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_unwind_closes_admission_and_is_visible_to_supervision() {
        let operations = Operations::default();
        let result = std::panic::catch_unwind(|| {
            let _worker = Worker(&operations);
            panic!("injected worker failure");
        });
        assert!(result.is_err());
        let metrics = operations.snapshot("test");
        assert!(!metrics.accepting);
        assert!(!metrics.worker_alive);
    }
}
