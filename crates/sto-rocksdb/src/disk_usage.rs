//! Physical range estimates retain the native generation used to locate a table.
use crate::{layout::Snapshot, Database, Error, MakoTimestamp, Result, MAX_KEY_BYTES};
use std::sync::Arc;

pub struct DiskUsage {
    snapshot: Arc<Snapshot>,
    table: u64,
}

/// Capacity and unavailable bytes on the filesystem containing the database.
pub struct FileSystemUsage {
    pub total: u64,
    pub used: u64,
}

impl Database {
    pub fn filesystem_usage(&self) -> Result<FileSystemUsage> {
        let stat = rustix::fs::statvfs(&self.root).map_err(std::io::Error::from)?;
        let total = stat
            .f_blocks
            .checked_mul(stat.f_frsize)
            .ok_or(Error::TooLarge)?;
        let available = stat
            .f_bavail
            .checked_mul(stat.f_frsize)
            .ok_or(Error::TooLarge)?;
        let used = total
            .checked_sub(available)
            .ok_or_else(|| Error::Corruption("filesystem availability exceeds capacity".into()))?;
        Ok(FileSystemUsage { total, used })
    }

    /// Lease physical-size estimates for one table. These are current SST
    /// estimates, not MVCC values; flushes and compaction can change them.
    pub fn disk_usage(&self, table: u64) -> Result<DiskUsage> {
        let (snapshot, _, _) = self.snapshot()?;
        snapshot.name(table)?;
        Ok(DiskUsage { snapshot, table })
    }
}

impl DiskUsage {
    /// Count the raw timestamped entries, including collapsed records and
    /// delete markers that a normal point read would hide.
    #[cfg(feature = "test-hooks")]
    pub fn physical_versions(&self, start: &[u8], end: &[u8]) -> Result<usize> {
        Self::check_range(start, end)?;
        let (native, name) = self.snapshot.native_family(self.table)?;
        let mut count = 0;
        native.scan_versions::<Error>(name, start, Some(end), |_, _, _| {
            count += 1;
            Ok(true)
        })?;
        Ok(count)
    }

    fn check_range(start: &[u8], end: &[u8]) -> Result<()> {
        if start.len() > MAX_KEY_BYTES || end.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    /// Subtract every retained version (including deletions) from the SST
    /// estimate. Compression and unflushed data can make this conservative.
    /// A cancelled scan returns None.
    pub fn reclaimable(
        &self,
        start: &[u8],
        end: &[u8],
        mut proceed: impl FnMut() -> bool,
    ) -> Result<Option<u64>> {
        let mut remaining = self.range(start, end)?;
        let mut interrupted = false;
        if remaining != 0 {
            let (native, family) = self.snapshot.native_family(self.table)?;
            native.scan_versions::<Error>(family, start, Some(end), |key, value, suffix| {
                if !proceed() {
                    interrupted = true;
                    return Ok(false);
                }
                self.snapshot
                    .decode_entry(value, MakoTimestamp::MAX, suffix)?;
                // Physical key = raw key, HLC and sequence/type trailer.
                let occupied = key.len() as u64 + suffix.len() as u64 + 8 + value.len() as u64;
                remaining = remaining.saturating_sub(occupied);
                Ok(remaining != 0)
            })?;
        }
        Ok((!interrupted).then_some(remaining))
    }

    /// Compact the raw row interval, preserving all retained versions.
    pub fn compact_range(&self, start: &[u8], end: &[u8]) -> Result<()> {
        Self::check_range(start, end)?;
        if start < end {
            let (native, name) = self.snapshot.native_family(self.table)?;
            if self.snapshot.published_cutoff().is_zero() {
                native.compact_range_cf(name, start, end)?;
            } else {
                native.compact_history_range(name, start, end)?;
            }
        }
        Ok(())
    }

    /// All retained values, headers and timestamped keys share this range.
    /// Shared WAL, table metadata and unflushed memtables are not attributed.
    pub fn range(&self, start: &[u8], end: &[u8]) -> Result<u64> {
        Self::check_range(start, end)?;
        if start >= end {
            return Ok(0);
        }
        let (native, name) = self.snapshot.native_family(self.table)?;
        Ok(native.approximate_disk_size_cf(name, start, end)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{row::Version, Command, CommitTime, Position, RequestId};

    fn version(value: &[u8], n: u64) -> Version<&[u8]> {
        Version {
            time: CommitTime::new(MakoTimestamp::new(n, 0, 1).unwrap(), Default::default()),
            generation: n,
            value: Some(value),
        }
    }

    #[test]
    fn compact_stale_ranges_preserves_data_versions_and_position() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path().join("db"), 1, true).unwrap();
        let position = Position { index: 1, term: 1 };
        let create = Command::create_table(
            1,
            RequestId {
                client: 17,
                sequence: 1,
            },
            "data".into(),
        )
        .unwrap()
        .encode()
        .unwrap();
        database.apply(position, &create).unwrap();
        let table = database.lookup_table("data").unwrap().unwrap().id;
        let rocks = database.rocks();
        // Use uncompressible bytes so the range is larger than a block on
        // both compressed and uncompressed native configurations.
        let mut rand = 0x1234_5678_abcd_ef12u64;
        let mut data = vec![0u8; 8192];
        for block in data.chunks_exact_mut(8) {
            rand ^= rand << 13;
            rand ^= rand >> 7;
            rand ^= rand << 17;
            block.copy_from_slice(&rand.to_ne_bytes());
        }
        let mut occupied = 0;
        for (n, value) in [(1, data.as_slice()), (2, b"current")] {
            for i in 0..512u16 {
                let key = i.to_be_bytes();
                let row = version(value, n).encode(table, &key).unwrap();
                occupied += (key.len() + 16 + 8 + row.bytes.len()) as u64;
                rocks.write_rows(&[row], &[]).unwrap();
            }
            rocks.native.flush().unwrap();
        }
        let usage = database.disk_usage(table).unwrap();
        let start = b"";
        let end = b"\xff";
        let before = usage.range(start, end).unwrap();
        assert_eq!(usage.reclaimable(start, end, || false).unwrap(), None);
        let stale = usage.reclaimable(start, end, || true).unwrap().unwrap();
        // The old layout replaced these bytes. All 1024 versions now remain
        // readable, so their full sizes must be excluded from this estimate.
        assert!(before > 4 * 1_048_576, "{before}");
        assert_eq!(stale, before.saturating_sub(occupied));
        assert_eq!(usage.range(start, end).unwrap(), before);
        usage.compact_range(start, end).unwrap();
        let after = usage.range(start, end).unwrap();
        assert!(after > 4 * 1_048_576, "{before} -> {after}");
        let mut retained = 0;
        rocks
            .native
            .snapshot()
            .unwrap()
            .scan_versions::<Error>("data", start, Some(end), |_, _, _| {
                retained += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!(retained, 1024);
        for i in 0..512u16 {
            for (n, value) in [(1, data.as_slice()), (2, b"current")] {
                let expected = version(value, n);
                assert_eq!(
                    rocks
                        .read(table, &i.to_be_bytes(), expected.time.timestamp())
                        .unwrap(),
                    expected.owned()
                );
            }
        }
        assert_eq!(database.applied().unwrap(), position);
        assert!(matches!(
            usage.compact_range(&vec![0; MAX_KEY_BYTES + 1], end),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn physical_sizes_include_versions_isolate_tables_and_survive_owner_drop() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path().join("db"), 1, true).unwrap();
        let mut tables = Vec::new();
        for (index, name) in [(1, "first"), (2, "second")] {
            let command = Command::create_table(
                1,
                RequestId {
                    client: 1,
                    sequence: index,
                },
                name.into(),
            )
            .unwrap()
            .encode()
            .unwrap();
            database
                .apply(Position { index, term: 1 }, &command)
                .unwrap();
            tables.push(database.lookup_table(name).unwrap().unwrap().id);
        }
        assert!(matches!(
            database.disk_usage(999),
            Err(Error::UnknownTable(999))
        ));
        let usage = database.disk_usage(tables[0]).unwrap();
        assert!(matches!(
            usage.range(&vec![0; MAX_KEY_BYTES + 1], b"z"),
            Err(Error::TooLarge)
        ));
        let rocks = database.rocks();
        for table in &tables {
            for number in 0..200_u16 {
                let key = number.to_be_bytes();
                let row = version(&[7; 8192], 1).encode(*table, &key).unwrap();
                rocks.write_rows(&[row], &[]).unwrap();
            }
        }
        assert_eq!(usage.range(b"", b"\xff").unwrap(), 0);
        rocks.native.flush().unwrap();
        let raw = rocks.native.snapshot().unwrap();
        let expected = raw.approximate_disk_size_cf("first", b"", b"\xff").unwrap();
        drop(raw);
        assert!(expected > 0);
        assert_eq!(usage.range(b"", b"\xff").unwrap(), expected);
        assert_eq!(usage.range(b"z", b"z").unwrap(), 0);
        assert_eq!(usage.range(b"z", b"a").unwrap(), 0);
        assert_eq!(usage.range(b"x", b"z").unwrap(), 0);
        drop(rocks);
        drop(database);
        assert_eq!(usage.range(b"", b"\xff").unwrap(), expected);
        drop(usage);
        let database = Database::open(directory.path().join("db"), 1, true).unwrap();
        assert_eq!(
            database
                .disk_usage(tables[0])
                .unwrap()
                .range(b"", b"\xff")
                .unwrap(),
            expected
        );
    }
}
