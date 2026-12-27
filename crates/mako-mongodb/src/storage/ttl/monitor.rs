//! A single monitor services the replicated and private catalogs. Only the
//! primary expires replicated data. Every voter owns its local expiration.
use super::{Pass, Store, Worker};
use crate::parameters::Parameters;
use bson::{doc, DateTime, Document};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Metrics {
    deleted: AtomicI64,
    passes: AtomicI64,
    subpasses: AtomicI64,
}

impl Metrics {
    pub(crate) fn snapshot(&self) -> Document {
        doc! {
            "collSubpassesIncreasedPriority": 0_i64,
            "deletedDocuments": self.deleted.load(Relaxed),
            "passes": self.passes.load(Relaxed),
            "subPasses": self.subpasses.load(Relaxed),
        }
    }

    fn advance(&self, store: &Store, worker: &mut Worker, current: &mut Option<Pass>) -> usize {
        let Some(pass) = current.as_mut() else {
            return 0;
        };
        let before = pass.deleted;
        let result = store.ttl_batch(worker, pass, DateTime::now());
        // ttl_batch only advances counters after a successful storage decision.
        self.deleted
            .fetch_add((pass.deleted - before) as i64, Relaxed);
        let subpasses = pass.subpasses;
        match result {
            Ok(true) => return subpasses,
            Ok(false) => (),
            Err(error) => eprintln!("MongoDB TTL expiration: {error}"),
        }
        *current = None;
        subpasses
    }
}

pub(crate) struct Monitor {
    last: Instant,
    replicated: Option<Pass>,
    private: Option<Pass>,
    subpasses: usize,
}

impl Monitor {
    pub(crate) fn new() -> Self {
        Self {
            last: Instant::now(),
            replicated: None,
            private: None,
            subpasses: 0,
        }
    }

    pub(crate) fn tick(
        &mut self,
        params: &Parameters,
        store: &Store,
        worker: &mut Worker,
        local: Option<&mut Worker>,
        writable: bool,
    ) -> bool {
        let limits = &params.limits;
        if !writable {
            self.replicated = None;
        }
        if self.replicated.is_none() && self.private.is_none() {
            if self.last.elapsed() < limits.ttl_interval() {
                return false;
            }
            self.last = Instant::now();
            if !limits.ttl_enabled() || !(writable || local.is_some()) {
                return false;
            }
            let policy = limits.ttl_policy();
            self.replicated = writable.then(|| Pass::with_policy(policy));
            self.private = local.as_ref().map(|_| Pass::with_policy(policy));
            self.subpasses = 1;
        }
        if !limits.ttl_enabled() {
            self.replicated = None;
            self.private = None;
            return false;
        }
        let metrics = &params.ttl;
        self.subpasses = self
            .subpasses
            .max(metrics.advance(store, worker, &mut self.replicated));
        if let (Some(private), Some(worker)) = (store.member_local(), local) {
            self.subpasses =
                self.subpasses
                    .max(metrics.advance(private, worker, &mut self.private));
        }
        if self.replicated.is_some() || self.private.is_some() {
            return true;
        }
        metrics.passes.fetch_add(1, Relaxed);
        metrics.subpasses.fetch_add(self.subpasses as i64, Relaxed);
        self.last = Instant::now();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn enabled_monitor_commits_each_batch_and_revisits_busy_indexes() {
        let params = Parameters::default();
        let limits = &params.limits;
        assert!(limits.startup("ttlMonitorSleepSecs", "0").is_err());
        assert!(limits.startup("ttlIndexDeleteTargetTimeMS", "-1").is_err());
        assert!(limits.startup("ttlMonitorEnabled", "yes").is_err());
        for (name, value) in [
            ("ttlMonitorEnabled", "false"),
            ("ttlMonitorSleepSecs", "1"),
            ("ttlMonitorSubPassTargetSecs", "0"),
            ("ttlIndexDeleteTargetTimeMS", "0"),
            ("ttlIndexDeleteTargetDocs", "2"),
            ("ttlMonitorBatchDeletes", "true"),
        ] {
            assert!(limits.startup(name, value).unwrap());
        }
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        let spec = crate::index_spec::normalize(&doc! {
            "name":"ttl", "key":{"expire":1}, "expireAfterSeconds":1
        })
        .unwrap();
        for name in ["first", "last"] {
            store
                .create_indexes(&mut worker, "expiry", name, std::slice::from_ref(&spec))
                .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for id in 0..65 {
                        tx.insert(
                            "expiry",
                            name,
                            &doc! {"_id":id, "expire":DateTime::from_millis(0)},
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        let mut monitor = Monitor::new();
        monitor.last -= Duration::from_secs(2);
        assert!(!monitor.tick(&params, &store, &mut worker, None, true));
        assert_eq!(params.ttl.deleted.load(Relaxed), 0);
        limits.startup("ttlMonitorEnabled", "true").unwrap();
        monitor.last -= Duration::from_secs(2);
        assert!(!monitor.tick(&params, &store, &mut worker, None, false));
        monitor.last -= Duration::from_secs(2);
        for _ in 0..1000 {
            if !monitor.tick(&params, &store, &mut worker, None, true) {
                break;
            }
        }
        let metrics = params.ttl.snapshot();
        assert_eq!(metrics.get_i64("deletedDocuments"), Ok(130));
        assert_eq!(metrics.get_i64("passes"), Ok(1));
        assert!(metrics.get_i64("subPasses").unwrap() > 1);
    }
}
