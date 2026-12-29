//! Historical reads share the native point and ordered range paths with STO.
use crate::{distributed::Row, history_core, Database, Error, MakoTimestamp, Result};
use std::ops::Bound;

pub(crate) fn stamp(time: MakoTimestamp) -> crate::history_core::Hlc {
    (time.physical_us(), time.logical(), time.origin())
}

pub(crate) const CUTOFF: &[u8] = &[0, 16];

/// Inclusive cutoff and the ordered position of the most recent history
/// command. A nonzero index at time zero distinguishes a live override
/// (including keep-all) from a DB which never had a history command.
pub type Mark = (MakoTimestamp, u64);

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
    pub fn history_mark(&self) -> Mark {
        self.rocks().history_mark()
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
