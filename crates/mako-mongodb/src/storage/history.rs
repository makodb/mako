//! Short-lived, majority-committed native snapshots on each replica.
//! Keep the lease itself in the cursor so a slow getMore stays on the same
//! view even when its timestamp has left the lookup window.
use super::*;
use bson::Timestamp;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_POINTS: usize = 1024;

#[derive(Clone)]
pub(crate) struct Point {
    pub(crate) at: Timestamp,
    snapshot: backend::ReadSnapshot,
    position: sto_rocksdb::Position,
    captured: Instant,
}

#[derive(Default)]
pub(crate) struct History(Mutex<VecDeque<Point>>);

impl History {
    pub(crate) fn expire(&self, window: Duration) {
        let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while history
            .front()
            .is_some_and(|p| p.captured.elapsed() > window)
        {
            history.pop_front();
        }
    }

    pub(crate) fn remember(&self, view: Option<Point>, window: Duration) {
        let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(view) = view else {
            // An uncaptured commit breaks continuity. Never substitute a
            // more distant snapshot for data changed at that position.
            history.clear();
            return;
        };
        if history.back().is_some_and(|old| old.at >= view.at) {
            return;
        }
        while history.len() >= MAX_POINTS
            || history
                .front()
                .is_some_and(|p| p.captured.elapsed() > window)
        {
            history.pop_front();
        }
        history.push_back(view);
    }

    fn lookup(&self, at: Timestamp, window: Duration) -> Result<Point> {
        let history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut point=history.iter().rev().find(|p|p.at<=at && p.captured.elapsed()<=window).cloned()
            .ok_or_else(||Error::new(239,"SnapshotTooOld",format!("Read timestamp Timestamp({}, {}) is older than the oldest available timestamp.",at.time,at.increment)))?;
        point.at = at;
        Ok(point)
    }
}

/// Owned by the Raft application thread. The retained views reference only
/// STO, never the Group that owns the host. Keep the index bounded even if
/// the maintenance thread is busy.
pub(in crate::storage) struct Replicated {
    pub(in crate::storage) table: u64,
    pub(in crate::storage) limits: Arc<crate::parameters::Limits>,
    pub(in crate::storage) history: Arc<History>,
}

impl Replicated {
    fn point(&self, db: &Arc<sto_rocksdb::Database>) -> Option<Point> {
        let (snapshot, position, value) = db
            .capture_read_snapshot(self.table, DocumentTransaction::REPLICA_TIME)
            .ok()?;
        let at = decode_document(value?).ok()?.get_timestamp("ts").ok()?;
        Some(Point {
            at,
            snapshot: backend::ReadSnapshot::Rocks(snapshot),
            position,
            captured: Instant::now(),
        })
    }

    pub(in crate::storage) fn applied(&self, db: &Arc<sto_rocksdb::Database>) {
        let window = self.limits.window();
        let view = if window.is_zero() {
            None
        } else {
            self.point(db)
        };
        self.history.remember(view, window);
    }

    pub(in crate::storage) fn reset(&self) {
        self.history.remember(None, Duration::ZERO);
    }
}

impl Worker {
    pub(crate) fn point(&self) -> Option<Point> {
        self.1.as_ref().and_then(|p| p.point.clone())
    }

    pub(super) fn capture_point(&mut self, at: Timestamp) -> Result<Point> {
        let mut tx = self.begin_snapshot_read()?;
        let snapshot = tx.capture_read_snapshot()?;
        let position = tx.position();
        tx.complete_read_only()?;
        Ok(Point {
            at,
            snapshot,
            position,
            captured: Instant::now(),
        })
    }
}

impl Store {
    pub(crate) fn replica_history(&self, limits: &Arc<crate::parameters::Limits>) -> Arc<History> {
        self.database.replica_history(self.table, limits)
    }

    pub(crate) fn read_point(
        &self,
        worker: &mut Worker,
        requested: Option<Timestamp>,
    ) -> Result<Point> {
        self.database.check_worker(worker)?;
        let node = self.replica.get().expect("replica set read");
        if self.group().is_some() {
            // A follower can apply between topology refresh and snapshot
            // acquisition. Read the timestamp from the view being returned.
            let point = self.read_transaction(worker, |tx| {
                let at = tx.restore_replica_time()?.ok_or_else(|| {
                    Error::new(94, "NotYetInitialized", "missing replica operation time")
                })?;
                Ok(Point {
                    at,
                    snapshot: tx.capture_read_snapshot()?,
                    position: tx.inner.position(),
                    captured: Instant::now(),
                })
            })?;
            node.committed(point.at);
            if let Some(at) = requested {
                node.check_time("atClusterTime", at)?;
                if at != point.at {
                    return node.history.lookup(at, node.limits.window());
                }
            }
            return Ok(point);
        }
        let _gate = self.lock_catalog()?;
        let current = node.last();
        if let Some(at) = requested {
            node.check_time("atClusterTime", at)?;
            if at != current {
                return node.history.lookup(at, node.limits.window());
            }
        }
        let point = worker.capture_point(current)?;
        node.history
            .remember(Some(point.clone()), node.limits.window());
        Ok(point)
    }

    pub(crate) fn batch_at(&self, point: Point) -> Box<batch::Pending> {
        let view = backend::View::new(self.table, point.snapshot.clone(), point.position);
        let mut pending = batch::Pending::new(view);
        pending.point = Some(point);
        pending
    }
}
