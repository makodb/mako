//! Physical range estimates retain the native generation used to locate a table.
use crate::{
    database::{table_key, version_key},
    layout::{Snapshot, META},
    Database, Error, Result, MAX_KEY_BYTES,
};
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
        if snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        Ok(DiskUsage { snapshot, table })
    }
}

impl DiskUsage {
    // Native row keys are unprefixed in the user family. Their STO versions
    // are addressed separately in the shared metadata family.
    fn visit_ranges(
        &self,
        start: &[u8],
        end: &[u8],
        mut visit: impl FnMut(&mako_rocksdb_store::Snapshot, &str, &[u8], &[u8]) -> Result<()>,
    ) -> Result<()> {
        if start.len() > MAX_KEY_BYTES || end.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        if start < end {
            let (native, name) = self.snapshot.native_family(self.table)?;
            visit(native, name, start, end)?;
            visit(
                native,
                META,
                &version_key(self.table, start),
                &version_key(self.table, end),
            )?;
        }
        Ok(())
    }

    /// Estimate obsolete SST bytes using the live key and value sizes in
    /// both physical ranges. Compressed or unflushed values can make this
    /// estimate conservative. A cancelled scan returns None.
    pub fn reclaimable(
        &self,
        start: &[u8],
        end: &[u8],
        mut proceed: impl FnMut() -> bool,
    ) -> Result<Option<u64>> {
        let mut remaining = self.range(start, end)?;
        let mut interrupted = false;
        self.visit_ranges(start, end, |native, family, start, end| {
            if remaining == 0 || interrupted {
                return Ok(());
            }
            native.scan_cf(
                family,
                start,
                Some(end),
                false,
                usize::MAX,
                &mut |key, value| {
                    if !proceed() {
                        interrupted = true;
                        return Ok(false);
                    }
                    // A physical internal key includes the sequence and type.
                    let occupied = key.len() as u64 + value.len() as u64 + 8;
                    remaining = remaining.saturating_sub(occupied);
                    Ok(remaining != 0)
                },
            )?;
            Ok(())
        })?;
        Ok((!interrupted).then_some(remaining))
    }

    /// Request manual compaction of the table's data and STO versions.
    /// This preserves logical keys, version records and the applied position.
    pub fn compact_range(&self, start: &[u8], end: &[u8]) -> Result<()> {
        self.visit_ranges(start, end, |native, family, start, end| {
            native.compact_range_cf(family, start, end)?;
            Ok(())
        })
    }

    /// Include both stored values and their per-key STO version records.
    /// Shared WAL, table metadata and unflushed memtables are not attributed.
    pub fn range(&self, start: &[u8], end: &[u8]) -> Result<u64> {
        let mut bytes = 0u64;
        self.visit_ranges(start, end, |native, family, start, end| {
            bytes = bytes
                .checked_add(native.approximate_disk_size_cf(family, start, end)?)
                .ok_or(Error::TooLarge)?;
            Ok(())
        })?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::data_key, Command, Position, RequestId};
    use mako_rocksdb_store::{BlobOp, Blobs};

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
        for i in 0..512u16 {
            let key = i.to_be_bytes();
            rocks
                .write_batch(&[
                    BlobOp::Put {
                        key: &data_key(table, &key),
                        val: &data,
                    },
                    BlobOp::Put {
                        key: &version_key(table, &key),
                        val: &1u64.to_ne_bytes(),
                    },
                ])
                .unwrap();
        }
        rocks.native.flush().unwrap();
        for i in 0..512u16 {
            let key = i.to_be_bytes();
            rocks
                .write_batch(&[
                    BlobOp::Put {
                        key: &data_key(table, &key),
                        val: b"current",
                    },
                    BlobOp::Put {
                        key: &version_key(table, &key),
                        val: &2u64.to_ne_bytes(),
                    },
                ])
                .unwrap();
        }
        rocks.native.flush().unwrap();
        let usage = database.disk_usage(table).unwrap();
        let start = b"";
        let end = b"\xff";
        let before = usage.range(start, end).unwrap();
        assert_eq!(usage.reclaimable(start, end, || false).unwrap(), None);
        let stale = usage.reclaimable(start, end, || true).unwrap().unwrap();
        assert!(stale > 1_048_576 && stale <= before, "{stale}/{before}");
        assert_eq!(usage.range(start, end).unwrap(), before);
        usage.compact_range(start, end).unwrap();
        let after = usage.range(start, end).unwrap();
        assert!(after < before, "{before} -> {after}");
        for i in 0..512u16 {
            let key = i.to_be_bytes();
            assert_eq!(
                rocks.get(&data_key(table, &key)).unwrap().unwrap(),
                b"current"
            );
            assert_eq!(
                rocks.get(&version_key(table, &key)).unwrap().unwrap(),
                2u64.to_ne_bytes()
            );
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
        // Write native test records directly to independently exercise both
        // physical namespaces; the production path only reads these ranges.
        for table in &tables {
            for number in 0..200_u16 {
                let key = number.to_be_bytes();
                rocks
                    .write_batch(&[
                        BlobOp::Put {
                            key: &data_key(*table, &key),
                            val: &vec![7; 8192],
                        },
                        BlobOp::Put {
                            key: &version_key(*table, &key),
                            val: &number.to_be_bytes(),
                        },
                    ])
                    .unwrap();
            }
        }
        assert_eq!(usage.range(b"", b"\xff").unwrap(), 0);
        rocks.native.flush().unwrap();
        let raw = rocks.native.snapshot().unwrap();
        let expected = raw.approximate_disk_size_cf("first", b"", b"\xff").unwrap()
            + raw
                .approximate_disk_size_cf(
                    META,
                    &version_key(tables[0], b""),
                    &version_key(tables[0], b"\xff"),
                )
                .unwrap();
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
