//! Historical reads share the native point and ordered range paths with STO.
use crate::{distributed::Row, history_core, Database, Error, MakoTimestamp, Result};
use std::ops::Bound;
use std::sync::{Arc, Mutex, Weak};

pub use crate::history_core::{
    installations_idle, latest_change, publication, routed_receipt, Publication,
};

pub(crate) fn stamp(time: MakoTimestamp) -> crate::history_core::Hlc {
    (time.physical_us(), time.logical(), time.origin())
}

pub(crate) const CUTOFF: &[u8] = &[0, 16];
/// The last settings or cutoff command can precede every retained log entry.
/// Copy its native term and cumulative receipt in the same batch as CUTOFF.
pub(crate) const CUTOFF_RECEIPT: &[u8] = &[0, 17];

/// Inclusive cutoff and the ordered position of the most recent history
/// command. A nonzero index at time zero distinguishes a live override
/// (including keep-all) from a DB which never had a history command.
pub type Mark = (MakoTimestamp, u64);
pub type Evidence = (Mark, Option<(u64, [u8; 32])>);

/// Only explicitly retained native reads have a pin. Current reads use
/// their RocksDB sequence, historical ones need that sequence *and* a
/// timestamp. Cloning a cursor shares its pin until the last reader exits.
pub(crate) struct Pin {
    pub time: MakoTimestamp,
    pub read_at: Option<MakoTimestamp>,
    pub epoch: u64,
}

#[derive(Default)]
pub(crate) struct Pins(Mutex<Vec<Weak<Pin>>>);

impl Pins {
    pub fn register(&self, pin: Pin, check: impl FnOnce() -> Result<()>) -> Result<Arc<Pin>> {
        let mut pins = crate::mutex(&self.0);
        check()?;
        if pins.len() == pins.capacity() {
            pins.retain(|p| p.strong_count() != 0);
        }
        let pin = Arc::new(pin);
        pins.push(Arc::downgrade(&pin));
        Ok(pin)
    }

    fn oldest(&self, epoch: u64) -> Option<MakoTimestamp> {
        let mut pins = crate::mutex(&self.0);
        let mut oldest: Option<MakoTimestamp> = None;
        pins.retain(|weak| {
            let Some(pin) = weak.upgrade() else {
                return false;
            };
            if epoch == pin.epoch {
                oldest = Some(oldest.map_or(pin.time, |t| t.min(pin.time)));
            }
            true
        });
        oldest
    }
}

pub(crate) fn evidence(rocks: &crate::layout::Store) -> Result<Evidence> {
    use mako_rocksdb_store::Blobs;
    let mark = rocks.history_mark();
    let receipt = match (mark.1, rocks.get(CUTOFF_RECEIPT)?) {
        (0, None) => None,
        (1.., Some(bytes)) if bytes.len() == 40 => {
            let term = u64::from_be_bytes(bytes[..8].try_into().unwrap());
            Some((term, bytes[8..].try_into().unwrap()))
        }
        _ => return Err(Error::Corruption("missing or invalid native history receipt".into())),
    };
    Ok((mark, receipt))
}

/// A native marker precedes every physical low, including on restart and
/// on the recipient of a checkpoint. Compare the original entry whenever
/// it has not already been folded into an authenticated checkpoint.
pub(crate) fn validate_native(rocks: &crate::layout::Store, head: crate::Position) -> Result<()> {
    let ((cutoff, index), receipt) = evidence(rocks)?;
    if let Some((term, hash)) = receipt {
        if cutoff.is_zero()
            || index > head.index
            || term == 0
            || term > head.term
            || (index >= crate::recovery::receipt_base(rocks, head, false)?
                && crate::recovery::fingerprint(rocks, index)? != (term, hash))
        {
            return Err(Error::Corruption("invalid native history authority".into()));
        }
    }
    Ok(())
}

pub(crate) fn decode_mark(
    bytes: &[u8],
) -> std::result::Result<Mark, mako_rocksdb_store::BlobError> {
    let invalid = || mako_rocksdb_store::BlobError::corruption("invalid history mark".into());
    if bytes.len() != 24 {
        return Err(invalid());
    }
    let cutoff =
        MakoTimestamp::from_be_bytes(bytes[..16].try_into().unwrap()).ok_or_else(invalid)?;
    let index = u64::from_be_bytes(bytes[16..].try_into().unwrap());
    if index == 0 || cutoff == MakoTimestamp::MAX {
        return Err(invalid());
    }
    Ok((cutoff, index))
}

/// Return the exact replicated boundary. A longer window cannot recover
/// history already retired. Unfinished includes prepared, undecided votes.
pub fn choose_cutoff(
    old: MakoTimestamp,
    window: Option<MakoTimestamp>,
    oldest: Option<MakoTimestamp>,
    unfinished: Option<MakoTimestamp>,
) -> MakoTimestamp {
    let (p, l, o) = history_core::choose_cutoff(
        stamp(old),
        window.map(stamp),
        oldest.map(stamp),
        unfinished.map(stamp),
    );
    MakoTimestamp::new(p, l, o).unwrap_or(MakoTimestamp::ZERO)
}

pub fn accept_cutoff(
    old: MakoTimestamp,
    next: MakoTimestamp,
    unfinished: Option<MakoTimestamp>,
) -> bool {
    next != MakoTimestamp::MAX
        && history_core::accept_cutoff(stamp(old), stamp(next), unfinished.map(stamp))
}

pub fn readable(cutoff: MakoTimestamp, at: MakoTimestamp) -> bool {
    history_core::readable(stamp(cutoff), stamp(at))
}

pub fn can_close(
    cutoff: MakoTimestamp,
    at: MakoTimestamp,
    pending: Option<MakoTimestamp>,
    vote: Option<MakoTimestamp>,
) -> bool {
    history_core::can_close(
        stamp(cutoff),
        stamp(at),
        pending.map(stamp),
        vote.map(stamp),
    )
}

pub fn grant_readable(generation: u64, ready: Option<MakoTimestamp>, at: MakoTimestamp) -> bool {
    history_core::grant_readable(generation, ready.map(stamp), stamp(at))
}

pub fn above_cutoff(cutoff: MakoTimestamp, proposed: MakoTimestamp) -> bool {
    history_core::above_cutoff(stamp(cutoff), stamp(proposed))
}

pub(crate) fn check_read(cutoff: MakoTimestamp, at: MakoTimestamp) -> Result<()> {
    if !readable(cutoff, at) {
        return Err(Error::SnapshotTooOld {
            requested: at,
            cutoff,
        });
    }
    Ok(())
}

pub(crate) fn native_low(cutoff: MakoTimestamp) -> Option<[u8; 16]> {
    if cutoff.is_zero() {
        return None;
    }
    history_core::native_low(history_core::pack(stamp(cutoff))).map(u128::to_be_bytes)
}

/// Internal half-open bounds can be one byte longer than a user key
/// because the successor of an included upper or excluded lower adds NUL.
pub(crate) fn valid_bound(key: &[u8]) -> bool {
    key.len() <= crate::MAX_KEY_BYTES
        || (key.len() == crate::MAX_KEY_BYTES + 1 && key.last() == Some(&0))
}

impl Database {
    pub fn oldest_native_read(&self) -> Option<MakoTimestamp> {
        let epoch = self.read_epoch.load(std::sync::atomic::Ordering::Acquire);
        self.pins.oldest(epoch)
    }

    // The leader accounts for its pins in the ordered decision. A follower
    // may already be serving an older view. Record the same logical cutoff,
    // but keep the physical low strictly below the first timestamp it needs
    // (the native low is the successor of the logical cutoff). Read the
    // published mark *before* inspecting pins. Registration rechecks that
    // mark under the same lock, so a late arrival cannot miss an advance.
    pub(crate) fn native_refresh_limit(&self, cutoff: MakoTimestamp) -> MakoTimestamp {
        choose_cutoff(
            MakoTimestamp::ZERO,
            Some(cutoff),
            None,
            self.oldest_native_read(),
        )
    }

    pub fn history_mark(&self) -> Mark {
        self.rocks().history_mark()
    }

    pub fn history_evidence(&self) -> Result<Evidence> {
        let _gate = crate::mutex(&self.apply_gate);
        evidence(&self.rocks())
    }

    pub fn history_cutoff(&self) -> MakoTimestamp {
        self.rocks().cutoff()
    }

    /// Never return a prefix of a page. A concurrent advance from below the
    /// request to exactly its timestamp can make a native seek fail. Even
    /// earlier cuts can zero a suffix after we captured the old floor.
    /// Retry only on strict progress, using the same requested time.
    fn historical<T>(
        &self,
        at: MakoTimestamp,
        mut read: impl FnMut(&crate::layout::Snapshot) -> Result<T>,
    ) -> Result<T> {
        loop {
            let (snapshot, _, _) = self.snapshot()?;
            check_read(snapshot.cutoff, at)?;
            let result = read(&snapshot);
            let current = self.history_cutoff();
            check_read(current, at)?;
            if snapshot.cutoff < current {
                continue;
            }
            return result;
        }
    }

    pub fn snapshot_get(&self, table: u64, key: &[u8], at: MakoTimestamp) -> Result<Row> {
        self.ensure_distributed()?;
        if !at.is_valid() || key.len() > crate::MAX_KEY_BYTES {
            return Err(Error::InvalidCommand("snapshot bounds"));
        }
        let version = self.historical(at, |snapshot| snapshot.read(table, key, at))?;
        Ok(Row {
            table,
            key: key.to_vec(),
            value: version.value,
            commit_time: version.time,
        })
    }
    pub fn snapshot_scan(
        &self,
        table: u64,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
        at: MakoTimestamp,
    ) -> Result<Vec<Row>> {
        self.ensure_distributed()?;
        let oversized = [lower, upper].iter().any(|bound| match bound {
            Bound::Unbounded => false,
            Bound::Included(key) | Bound::Excluded(key) => !valid_bound(key),
        });
        if !at.is_valid() || limit == 0 || limit > 4096 || oversized {
            return Err(Error::InvalidCommand("snapshot bounds"));
        }
        // The least byte string strictly greater than k is k followed by NUL.
        let mut lo;
        let start = match lower {
            Bound::Unbounded => b"".as_slice(),
            Bound::Included(key) => key,
            Bound::Excluded(key) => {
                lo = key.to_vec();
                lo.push(0);
                &lo
            }
        };
        let mut hi;
        let end = match upper {
            Bound::Unbounded => None,
            Bound::Excluded(key) => Some(key),
            Bound::Included(key) => {
                hi = key.to_vec();
                hi.push(0);
                Some(hi.as_slice())
            }
        };
        self.historical(at, |snapshot| {
            let mut rows = Vec::new();
            let mut bytes = 0usize;
            snapshot.visit(table, start, end, reverse, at, |key, version| {
                if let Some(value) = version.value {
                    bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                    if bytes > sto_core::limits::MAX_TRANSACTION_BYTES {
                        return Err(Error::TooLarge);
                    }
                    rows.push(Row {
                        table,
                        key: key.to_vec(),
                        value: Some(value.to_vec()),
                        commit_time: version.time,
                    });
                }
                Ok(rows.len() < limit)
            })?;
            Ok(rows)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{distributed::Prefix, CommitTime, Position};

    #[test]
    fn journal_history_lows_follow_only_successful_row_flushes() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let root = tempfile::tempdir().unwrap();
        let mut dir = crate::directory::lock(&root.path().join("db"), true).unwrap();
        dir.enable_local_journal();
        let db = Database::open_locked(dir, 7, true, None, crate::Placement::Local).unwrap();
        let table = db.distributed_table(1).unwrap();
        let low = || db.rocks().native.history_low(&table.name).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        assert!(db
            .bind_local_journal(Arc::new(move || {
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(std::io::Error::other("injected journal sync failure"));
                }
                Ok(())
            }))
            .unwrap());
        let ts = |at| MakoTimestamp::new(at, 0, 1).unwrap();
        for at in [10, 20, 30] {
            let row = Row {
                table: 1,
                key: vec![1],
                value: Some(vec![at as u8]),
                commit_time: CommitTime::new(ts(at), Default::default()),
            };
            db.apply_distributed(None, &[row], &vec![]).unwrap();
        }
        let mark = |index, at| {
            let prefix = Prefix {
                position: Position { index, term: 1 },
                fingerprint: [index as u8; 32],
            };
            db.record_history(&prefix, ts(at), &vec![]).unwrap();
            db.refresh_history().unwrap();
            assert_eq!(db.history_mark(), (ts(at), index));
        };
        mark(1, 10);
        mark(2, 20);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(low(), None);
        assert!(matches!(
            db.snapshot_get(1, &[1], ts(10)),
            Err(Error::SnapshotTooOld { .. })
        ));
        assert!(db.flush_history().is_err());
        db.refresh_history().unwrap();
        assert_eq!(low(), None);

        // A new mark races ahead of the previous drain. Background edits
        // may use 20 while 30 is still only in the journal and memtables.
        db.flush_local(false).unwrap();
        mark(3, 30);
        assert_eq!(low(), native_low(ts(20)));
        db.flush_history().unwrap();
        assert_eq!(low(), native_low(ts(30)));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn logged_cutoff_protects_reads_and_admission_before_manifest_edits() {
        let root = tempfile::tempdir().unwrap();
        let open = || Database::open_distributed(root.path().join("db"), 7, true).unwrap();
        let db = open();
        let table = db.distributed_table(1).unwrap();
        let prefix = |index| Prefix {
            position: Position { index, term: 1 },
            fingerprint: [index as u8; 32],
        };
        let before = MakoTimestamp::new(10, 0, 1).unwrap();
        let cut = MakoTimestamp::new(20, 0, 1).unwrap();
        let next = cut.with_origin(2).unwrap();
        let row = |key: u8, at, value: Option<u8>| Row {
            table: 1,
            key: vec![key],
            value: value.map(|v| vec![v]),
            commit_time: CommitTime::new(at, Default::default()),
        };
        db.apply_distributed(
            None,
            &[row(1, before, Some(1)), row(2, before, Some(2))],
            &vec![],
        )
        .unwrap();
        let anchor = row(1, cut, Some(3));
        db.apply_distributed(None, &[anchor.clone(), row(2, cut, None)], &vec![])
            .unwrap();
        db.apply_distributed(
            None,
            &[row(1, next, Some(4)), row(2, next, Some(5))],
            &vec![],
        )
        .unwrap();
        db.record_history(&prefix(1), cut, &vec![]).unwrap();
        let low = |db: &Database| db.rocks().native.history_low(&table.name).unwrap();
        assert_eq!(db.history_mark(), (cut, 1));
        assert_eq!(
            low(&db),
            None,
            "ordered apply performed a native MANIFEST edit"
        );
        let check = |db: &Database| {
            assert!(matches!(
                db.snapshot_get(1, &[1], before),
                Err(Error::SnapshotTooOld { .. })
            ));
            assert_eq!(db.snapshot_get(1, &[1], cut).unwrap(), anchor);
            assert_eq!(db.snapshot_get(1, &[2], cut).unwrap().value, None);
            for reverse in [true, false] {
                assert_eq!(
                    db.snapshot_scan(1, Bound::Unbounded, Bound::Unbounded, reverse, 3, cut)
                        .unwrap(),
                    std::slice::from_ref(&anchor)
                );
            }
        };
        check(&db);
        assert!(matches!(
            db.apply_distributed(None, &[row(3, cut, Some(6))], &vec![]),
            Err(Error::StaleCommitTime)
        ));
        drop(db);
        // A stop between the two stages must finish the MANIFEST work.
        let db = open();
        assert_eq!(low(&db), Some(next.to_be_bytes()));
        check(&db);
    }

    #[test]
    fn background_lows_follow_only_families_with_uncovered_writes() {
        let root = tempfile::tempdir().unwrap();
        let open = || Database::open_distributed(root.path().join("db"), 7, true).unwrap();
        let db = open();
        let first = db.distributed_table(1).unwrap();
        let other = db.distributed_table(2).unwrap();
        let ts = |at| MakoTimestamp::new(at, 0, 1).unwrap();
        let row = |table, key: u8, at| Row {
            table,
            key: vec![key],
            value: Some(vec![key]),
            commit_time: CommitTime::new(ts(at), Default::default()),
        };
        let advance = |db: &Database, index, at| {
            db.record_history(
                &Prefix {
                    position: Position { index, term: 1 },
                    fingerprint: [index as u8; 32],
                },
                ts(at),
                &vec![],
            )
            .unwrap();
            db.refresh_history().unwrap();
        };
        let lows = |db: &Database| {
            [&first, &other].map(|t| db.rocks().native.history_low(&t.name).unwrap())
        };
        db.apply_distributed(None, &[row(1, 0, 10), row(2, 0, 10)], &vec![])
            .unwrap();
        advance(&db, 1, 10);
        let low = |at| native_low(ts(at));
        assert_eq!(lows(&db), [low(10), low(10)]);

        // Keep a family pending until the greatest HLC (not the last
        // element in the batch) is covered, even in the absence of writes.
        db.apply_distributed(None, &[row(1, 1, 30), row(1, 2, 15)], &vec![])
            .unwrap();
        advance(&db, 2, 20);
        assert_eq!(lows(&db), [low(20), low(10)]);
        advance(&db, 3, 25);
        assert_eq!(lows(&db), [low(25), low(10)]);
        drop(db);
        // Recovery has only the database clock as a conservative bound.
        let db = open();
        advance(&db, 4, 30);
        assert_eq!(lows(&db), [low(30), low(30)]);
        db.apply_distributed(None, &[row(2, 0, 40)], &vec![])
            .unwrap();
        advance(&db, 5, 40);
        assert_eq!(lows(&db), [low(30), low(40)]);
    }

    #[test]
    fn cold_flush_makes_progress_without_the_application_gate() {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open_distributed_with_tables(
            root.path().join("db"),
            7,
            true,
            &[crate::Table {
                id: 1,
                name: "default".into(),
            }],
        )
        .unwrap();
        let at = MakoTimestamp::new(100, 1, 1).unwrap();
        db.apply_distributed(
            None,
            &[Row {
                table: 1,
                key: b"a".to_vec(),
                value: Some(b"old".to_vec()),
                commit_time: CommitTime::new(at, Default::default()),
            }],
            &vec![],
        )
        .unwrap();
        db.record_history(
            &Prefix {
                position: Position { index: 1, term: 1 },
                fingerprint: [1; 32],
            },
            at,
            &vec![],
        )
        .unwrap();
        let entries = || {
            db.property_int_value("rocksdb.num-entries-active-mem-table")
                .unwrap()
        };
        assert_eq!(entries(), Some(1));
        // Hold admission to the serialized application path until the
        // background flush completes. Neither can wait on the other.
        std::thread::scope(|scope| {
            let gate = crate::mutex(&db.apply_gate);
            let (send, recv) = std::sync::mpsc::channel();
            let database = &db;
            scope.spawn(move || {
                let _ = send.send(
                    database
                        .refresh_history()
                        .and_then(|()| database.flush_history()),
                );
            });
            let result = recv.recv_timeout(std::time::Duration::from_secs(5));
            drop(gate);
            result
                .expect("hourly flush blocked behind foreground apply")
                .unwrap();
        });
        assert_eq!(entries(), Some(0));
        assert_eq!(
            db.rocks().native.history_low("default").unwrap(),
            native_low(at)
        );
        assert_eq!(db.snapshot_get(1, b"a", at).unwrap().value.unwrap(), b"old");
    }

    #[test]
    fn cutoff_passing_a_running_scan_discards_the_page_in_both_directions() {
        for reverse in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let db = Database::open_distributed(root.path().join("db"), 7, true).unwrap();
            db.distributed_table(1).unwrap();
            let at = MakoTimestamp::new(100, 1, 1).unwrap();
            let cutoff = at.with_origin(2).unwrap();
            let rows = [b"a", b"b", b"c"].map(|key| Row {
                table: 1,
                key: key.to_vec(),
                value: Some(vec![1]),
                commit_time: CommitTime::new(at, Default::default()),
            });
            db.apply_distributed(None, &rows, &vec![]).unwrap();
            let mut visited = 0;
            let page = db.historical(at, |snapshot| {
                let mut collected = Vec::new();
                snapshot.visit(1, b"", None, reverse, at, |key, _| {
                    collected.push(key.to_vec());
                    visited += 1;
                    if visited == 1 {
                        db.apply_history(
                            &Prefix {
                                position: Position { index: 1, term: 1 },
                                fingerprint: [1; 32],
                            },
                            cutoff,
                            &vec![],
                        )?;
                    }
                    Ok(true)
                })?;
                Ok(collected)
            });
            assert!(visited > 0);
            assert!(
                matches!(page, Err(Error::SnapshotTooOld { requested, cutoff: c })
                if requested == at && c == cutoff)
            );
        }
    }
}
