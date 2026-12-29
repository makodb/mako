//! MongoDB's logical clock can run ahead of wall time. The version of the
//! operation-time marker written with the documents supplies the exact HLC.
//! Only active reads, cursors and transactions retain native sequence views.
use super::*;
use bson::Timestamp;
#[cfg(any(test, feature = "test-memory"))]
use std::time::Instant;
use std::time::{Duration, SystemTime};
use sto_rocksdb::MakoTimestamp;

#[cfg(test)]
mod tests;

// Keep the existing client lookup bound, independently of physical retention.
const MAX_POINTS: usize = 1024;

#[derive(Clone)]
pub(crate) struct Point {
    pub(crate) at: Timestamp,
    snapshot: backend::ReadSnapshot,
    position: sto_rocksdb::Position,
}

fn too_old(at: Timestamp) -> Error {
    Error::new(
        239,
        "SnapshotTooOld",
        format!(
            "Read timestamp Timestamp({}, {}) is older than the oldest available timestamp.",
            at.time, at.increment
        ),
    )
}

// The test backend has no durable HLC. Its row history lives only for the
// lifetime of a memory lease. Never put RocksDB views into this queue.
#[cfg(any(test, feature = "test-memory"))]
#[derive(Default)]
pub(crate) struct History(Mutex<std::collections::VecDeque<(Instant, Point)>>);

#[cfg(any(test, feature = "test-memory"))]
impl History {
    pub(crate) fn expire(&self, window: Duration) {
        let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while history.front().is_some_and(|(t, _)| t.elapsed() > window) {
            history.pop_front();
        }
    }

    pub(crate) fn remember(&self, view: Option<Point>, window: Duration) {
        let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(view) = view else {
            history.clear();
            return;
        };
        debug_assert!(matches!(view.snapshot, backend::ReadSnapshot::Memory(_)));
        if history.back().is_some_and(|(_, old)| old.at >= view.at) {
            return;
        }
        while history.len() >= MAX_POINTS
            || history.front().is_some_and(|(t, _)| t.elapsed() > window)
        {
            history.pop_front();
        }
        history.push_back((Instant::now(), view));
    }

    fn lookup(&self, at: Timestamp, window: Duration) -> Result<Point> {
        let history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (_, point) = history
            .iter()
            .rev()
            .find(|(t, p)| p.at <= at && t.elapsed() <= window)
            .ok_or_else(|| too_old(at))?;
        Ok(Point {
            at,
            ..point.clone()
        })
    }
}

impl Worker {
    pub(crate) fn point(&self) -> Option<Point> {
        self.1.as_ref().and_then(|p| p.point.clone())
    }

    pub(crate) fn capture_point(&mut self, at: Timestamp) -> Result<Point> {
        let mut tx = self.begin_snapshot_read()?;
        let snapshot = tx.capture_read_snapshot()?;
        let position = tx.position();
        tx.complete_read_only()?;
        Ok(Point {
            at,
            snapshot,
            position,
        })
    }
}

impl Store {
    pub(crate) fn read_point(
        &self,
        worker: &mut Worker,
        requested: Option<Timestamp>,
    ) -> Result<Point> {
        self.database.check_worker(worker)?;
        let node = self.replica.get().expect("replica set read");
        #[cfg(any(test, feature = "test-memory"))]
        if !self.persistent() {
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
            return Ok(point);
        }

        let mut missed = None;
        loop {
            // A follower can apply between topology refresh and acquisition.
            // Read the marker and its older versions from one native sequence.
            let gate = self.lock_catalog()?;
            let mut tx = worker.begin_snapshot_read()?;
            let marker = DocumentTransaction::REPLICA_TIME;
            let bytes = tx.get_read_only(self.table, marker)?.ok_or_else(|| {
                Error::new(94, "NotYetInitialized", "missing replica operation time")
            })?;
            let current = decode_document(bytes)?.get_timestamp("ts").map_err(|_| {
                Error::new(1, "InternalError", "invalid replica set operation time")
            })?;
            self.clock.observe(current);
            node.committed(current);
            let at = requested.unwrap_or(current);
            if at > current {
                node.check_time("atClusterTime", at)?;
                // A topology refresh saw a later applied entry. Do not
                // spin if even the next acquisition has the same position.
                if missed.replace(tx.position()) == Some(tx.position()) {
                    return Err(Error::new(
                        1,
                        "InternalError",
                        "operation time ahead of local replica data",
                    ));
                }
                continue;
            }
            let mut snapshot = tx.capture_read_snapshot()?;
            if at < current {
                let view = match &mut snapshot {
                    backend::ReadSnapshot::Rocks(view) => view,
                    #[cfg(any(test, feature = "test-memory"))]
                    backend::ReadSnapshot::Memory(_) => unreachable!(),
                };
                // On a group only the ordered mark can expire history. A
                // follower's own setting or wall clock cannot change it.
                let local = if self.group().is_none() && node.shard_peer.is_none() {
                    boundary(node.limits.window(), SystemTime::now())
                } else {
                    None
                };
                let selected =
                    view.select_version(self.table, marker, MAX_POINTS, |time, bytes| {
                        if local.is_some_and(|floor| time < floor) {
                            return Ok(false);
                        }
                        let op = crate::codec::decode(bytes)
                            .ok()
                            .and_then(|d| d.get_timestamp("ts").ok())
                            .ok_or_else(|| {
                                sto_rocksdb::Error::Corruption("invalid operation time".into())
                            })?;
                        Ok(op <= at)
                    });
                match selected {
                    Ok(true) => (),
                    Ok(false) | Err(sto_rocksdb::Error::SnapshotTooOld { .. }) => {
                        return Err(too_old(at))
                    }
                    Err(sto_rocksdb::Error::Conflict) => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            let position = tx.position();
            drop(gate);
            tx.complete_read_only()?;
            return Ok(Point {
                at,
                snapshot,
                position,
            });
        }
    }

    pub(crate) fn batch_at(&self, point: Point) -> Box<batch::Pending> {
        let view = backend::View::new(self.table, point.snapshot.clone(), point.position);
        let mut pending = batch::Pending::new(view);
        pending.point = Some(point);
        pending
    }
}

// Zero has no wall-clock bound. In particular, a clock step backwards
// cannot make an old version reappear or strand an otherwise idle database.
fn boundary(window: Duration, now: SystemTime) -> Option<MakoTimestamp> {
    if window.is_zero() {
        return Some(MakoTimestamp::MAX);
    }
    let elapsed = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .checked_sub(window)?;
    MakoTimestamp::new(elapsed.as_micros().try_into().ok()?, 0, 1)
}

// A position in the existing application log. No synthetic MongoDB oplog
// operation or new cluster time is exposed to clients or change streams.
pub(super) const TAG: &[u8] = b"MG-HLC01";

fn command(group: u64, cutoff: MakoTimestamp) -> Vec<u8> {
    [TAG, &group.to_be_bytes(), &cutoff.to_be_bytes()].concat()
}

pub(super) fn decode(group: u64, bytes: &[u8]) -> sto_rocksdb::Result<MakoTimestamp> {
    let invalid = || sto_rocksdb::Error::InvalidCommand("malformed document history entry");
    let (identity, time) = bytes.split_first_chunk::<8>().ok_or_else(invalid)?;
    if *identity != group.to_be_bytes() {
        return Err(sto_rocksdb::Error::WrongGroup);
    }
    MakoTimestamp::from_be_bytes(time.try_into().map_err(|_| invalid())?).ok_or_else(invalid)
}

impl Store {
    // Caller is the sole maintenance worker. Under the document commit gate
    // there is no unfinished native decision. Prepared MongoDB transactions
    // retain their overlay, or durable intent rows for a sharded deployment.
    fn advance_history(&self, window: Duration, now: SystemTime) -> Result<()> {
        let Some(bound) = boundary(window, now) else {
            return Ok(());
        };
        let db = match &self.database {
            Database::Rocks(db) => db,
            #[cfg(any(test, feature = "test-memory"))]
            Database::Memory(_) => return Ok(()),
        };
        if self
            .replica
            .get()
            .is_some_and(|node| node.shard_peer.is_some())
        {
            return Ok(());
        }
        let _gate = self.lock_catalog()?;
        if !self.diagnostic_write_allowed()? {
            return Ok(());
        }
        let term = self.group().map(backend::raft::Group::term);
        if term == Some(0) {
            return Ok(());
        }
        let clock = db.native_clock()?;
        let old = db.history_cutoff();
        let next = sto_rocksdb::history::choose_cutoff(
            old,
            Some(bound.min(clock)),
            db.oldest_native_read(),
            None,
        );
        // As in the runtime, coalesce edits for long windows. Never generate
        // an endless journal of identical cutoffs on an idle server.
        let step = (window.as_secs() / 20).min(30) * 1_000_000;
        if next == old
            || (!old.is_zero() && next < clock && next.physical_us() - old.physical_us() < step)
        {
            return Ok(());
        }
        let bytes = command(db.group(), next);
        if let (Some(group), Some(term)) = (self.group(), term) {
            group.advance_history(term, bytes)?;
        } else {
            let position = sto_rocksdb::Position {
                index: db
                    .applied()?
                    .index
                    .checked_add(1)
                    .ok_or(sto_rocksdb::Error::VersionExhausted)?,
                term: 1,
            };
            let prefix = sto_rocksdb::distributed::Prefix {
                position,
                fingerprint: Sha256::digest(&bytes).into(),
            };
            db.record_native_history(&prefix, next, backend::LOCAL_CLIENT)?;
        }
        Ok(())
    }

    pub(crate) fn maintain_history(
        &self,
        window: Duration,
        writable: bool,
        flush: bool,
    ) -> Result<()> {
        if writable {
            self.advance_history(window, SystemTime::now())?;
        }
        // Always retry the native low. A secondary may have dropped an old
        // read since the last tick without receiving another log entry.
        match &self.database {
            Database::Rocks(db) if !db.history_cutoff().is_zero() => {
                db.refresh_history()?;
                cut("mongo-history-low");
                db.flush_history_if_due(flush)?;
            }
            _ => (),
        }
        if let Some(private) = self.member_local() {
            private.maintain_history(window, true, flush)?;
        }
        Ok(())
    }
}
