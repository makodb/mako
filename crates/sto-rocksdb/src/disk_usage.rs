//! Physical range estimates retain the native generation used to locate a table.
use crate::{
    database::{data_key, table_key, version_key},
    Database, Error, Result, MAX_KEY_BYTES,
};
use mrx_rocks::Snapshot;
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
    /// Include both stored values and their per-key STO version records.
    /// Shared WAL, table metadata and unflushed memtables are not attributed.
    pub fn range(&self, start: &[u8], end: &[u8]) -> Result<u64> {
        if start.len() > MAX_KEY_BYTES || end.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        if start >= end {
            return Ok(0);
        }
        let values = self
            .snapshot
            .approximate_disk_size(&data_key(self.table, start), &data_key(self.table, end))?;
        let versions = self.snapshot.approximate_disk_size(
            &version_key(self.table, start),
            &version_key(self.table, end),
        )?;
        values.checked_add(versions).ok_or(Error::TooLarge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Position, RequestId};
    use mrx_core::{BlobOp, Blobs};

    #[test]
    fn physical_sizes_include_versions_isolate_tables_and_survive_owner_drop() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(directory.path(), 1, true).unwrap();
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
        rocks.flush().unwrap();
        let expected = rocks
            .approximate_disk_size(&data_key(tables[0], b""), &data_key(tables[0], b"\xff"))
            .unwrap()
            + rocks
                .approximate_disk_size(
                    &version_key(tables[0], b""),
                    &version_key(tables[0], b"\xff"),
                )
                .unwrap();
        assert!(expected > 0);
        assert_eq!(usage.range(b"", b"\xff").unwrap(), expected);
        assert_eq!(usage.range(b"z", b"z").unwrap(), 0);
        assert_eq!(usage.range(b"z", b"a").unwrap(), 0);
        assert_eq!(usage.range(b"x", b"z").unwrap(), 0);
        drop(rocks);
        drop(database);
        assert_eq!(usage.range(b"", b"\xff").unwrap(), expected);
        drop(usage);
        let database = Database::open(directory.path(), 1, true).unwrap();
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
