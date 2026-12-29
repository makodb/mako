//! Historical reads share the native point and ordered range paths with STO.
use crate::{distributed::Row, Database, Error, MakoTimestamp, Result};
use std::ops::Bound;

pub(crate) fn stamp(time: MakoTimestamp) -> crate::history_core::Hlc {
    (time.physical_us(), time.logical(), time.origin())
}

/// Internal half-open bounds can be one byte longer than a user key
/// because the successor of an included upper or excluded lower adds NUL.
pub(crate) fn valid_bound(key: &[u8]) -> bool {
    key.len() <= crate::MAX_KEY_BYTES
        || (key.len() == crate::MAX_KEY_BYTES + 1 && key.last() == Some(&0))
}

impl Database {
    pub fn snapshot_get(&self, table: u64, key: &[u8], at: MakoTimestamp) -> Result<Row> {
        self.ensure_distributed()?;
        if !at.is_valid() || key.len() > crate::MAX_KEY_BYTES {
            return Err(Error::InvalidCommand("snapshot bounds"));
        }
        let (snapshot, _, _) = self.snapshot()?;
        let version = snapshot.read(table, key, at)?;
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
        let (snapshot, _, _) = self.snapshot()?;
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
    }
}
