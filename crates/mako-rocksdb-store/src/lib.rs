//! Mako's byte-store contract over the maintained `rocksdb` crate.
//! Native ownership, error allocation and iterator lifetimes belong to upstream.
#![forbid(unsafe_code)]

use rocksdb::{
    BoundColumnFamily, DBRecoveryMode, DBWithThreadMode, FlushOptions, MultiThreaded, Options,
    Range, ReadOptions, WriteBatch, WriteOptions,
};
type DB = DBWithThreadMode<MultiThreaded>;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(feature = "s3-sim")]
mod cloud;
#[cfg(feature = "s3-sim")]
pub use mako_rocksdb_cloud::Simulator;

mod bytes;
mod local;
mod options;
pub use bytes::{BlobError, BlobOp, Blobs, BoundedEntryVisitor, EntryVisitor};
pub mod versioned;

fn error(error: rocksdb::Error) -> BlobError {
    let message = format!("rocksdb: {error}");
    match error.kind() {
        rocksdb::ErrorKind::Corruption | rocksdb::ErrorKind::ColumnFamilyDropped => {
            BlobError::corruption(message)
        }
        rocksdb::ErrorKind::Busy => {
            std::io::Error::new(std::io::ErrorKind::WouldBlock, message).into()
        }
        _ => BlobError::storage(message),
    }
}

/// Durability of each atomic batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// WAL enabled, with an fsync before acknowledging the batch.
    Sync,
    /// Synchronous until a local transaction journal takes responsibility
    /// for replay. The journal must be forced before any memtable flush.
    Journal,
    /// WAL enabled, with asynchronous disk persistence.
    Wal,
    /// WAL disabled. Requires another durable authority for recovery.
    None,
}

/// SST layout for new files. Existing files can be read with either policy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlockLayout {
    #[default]
    Default,
    /// Separate small metadata from neighboring large values in SST blocks.
    LargeValues,
}

impl BlockLayout {
    fn family_options(self) -> Result<Options, BlobError> {
        match self {
            Self::Default => Ok(Options::default()),
            // Small blocks with an early split keep metadata out of oversized
            // blocks. Full separator keys and a Bloom filter avoid fetching
            // those blocks for seeks into gaps and absent point reads.
            Self::LargeValues => Options::default()
                .get_options_from_string(concat!(
                    "block_based_table_factory={block_size=1024;block_size_deviation=99;",
                    "index_type=kBinarySearchWithFirstKey;index_shortening=kNoShortening;",
                    "filter_policy=bloomfilter:10:false;}"
                ))
                .map_err(error),
        }
    }
}

/// Keep this database generation's obsolete files during an external snapshot.
pub struct FileRetention(Option<Arc<RocksBlobs>>);

impl FileRetention {
    /// Release this guard's hold, independently of any overlapping backup.
    pub fn release(&mut self) -> Result<(), BlobError> {
        if let Some(owner) = &self.0 {
            owner.db.enable_file_deletions().map_err(error)?;
            self.0 = None;
        }
        Ok(())
    }
}

impl Drop for FileRetention {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// Stop the test process without dropping native handles or running C++
/// exit handlers while RocksDB background threads are active. The optional
/// occurrence number selects e.g. an import batch or a group member.
#[cfg(feature = "test-hooks")]
pub fn adoption_crash_point(point: &str) {
    if let Ok(spec) = std::env::var("STO_ROCKS_ADOPTION_CRASH") {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static VISITS: AtomicUsize = AtomicUsize::new(0);
        let (name, nth) = spec
            .split_once(':')
            .map_or((spec.as_str(), 1), |(name, n)| {
                (name, n.parse().expect("invalid adoption cut number"))
            });
        if name == point && VISITS.fetch_add(1, Ordering::Relaxed) + 1 == nth {
            signal_hook::low_level::exit(86);
        }
    }
}

/// Synchronous observations around a batch submission, not inside the native WAL.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteBatchHookPoint {
    BatchConstructed,
    BeforeWrite,
    AfterWrite,
}

/// Persistent rows, shared by the direct engine and optional Masstree checkpoint path.
pub struct RocksBlobs {
    path: PathBuf,
    db: DB,
    // Drop the DB before releasing its cloud generation lease.
    #[cfg(feature = "s3-sim")]
    cloud: Option<cloud::Lease>,
    family_options: Options,
    families: Mutex<Vec<String>>,
    write: WriteOptions,
    local: Option<local::Rows>,
    #[cfg(feature = "test-hooks")]
    write_batch_observer: Option<Arc<dyn Fn(WriteBatchHookPoint) + Send + Sync + 'static>>,
}

fn strict() -> Result<Options, BlobError> {
    let mut o = options::database().map_err(error)?;
    o.set_use_fsync(true);
    o.set_paranoid_checks(true);
    o.set_track_and_verify_wals_in_manifest(true);
    o.set_wal_recovery_mode(DBRecoveryMode::AbsoluteConsistency);
    o.set_unordered_write(false);
    Ok(o)
}

impl RocksBlobs {
    /// Inspect a stopped generation or an immutable checkpoint, including
    /// pending WAL records. A normal native open can roll the manifest, write
    /// OPTIONS, rotate LOG or recover a WAL into an SST even without a put.
    pub fn inspect_checkpoint(path: &Path) -> Result<Self, BlobError> {
        let options = strict()?;
        let families = Self::inspection_families(&options, path)?;
        let db = DB::open_cf_for_read_only(&options, path, &families, false).map_err(error)?;
        Ok(Self::inspection(path, db, families))
    }

    fn inspection_families(options: &Options, path: &Path) -> Result<Vec<String>, BlobError> {
        // Some native open paths create their directory. Refuse an absent
        // selected generation before calling into the binding.
        match std::fs::metadata(path.join("CURRENT")) {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => return Err(BlobError::corruption("missing native CURRENT".into())),
        }
        DB::list_cf(options, path).map_err(error)
    }

    fn inspection(path: &Path, db: DB, families: Vec<String>) -> Self {
        Self {
            path: path.into(),
            db,
            #[cfg(feature = "s3-sim")]
            cloud: None,
            family_options: Options::default(),
            families: Mutex::new(families),
            write: WriteOptions::default(),
            local: None,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        }
    }

    pub fn property_int_value(&self, name: &str) -> Result<Option<u64>, BlobError> {
        if name == "mako.native-sequence-number" {
            return Ok(Some(self.db.latest_sequence_number()));
        }
        if name == "mako.native-background-busy" {
            use rocksdb::properties::{
                COMPACTION_PENDING, MEM_TABLE_FLUSH_PENDING, NUM_RUNNING_COMPACTIONS,
                NUM_RUNNING_FLUSHES,
            };

            // Pending work is per family, including the internal metadata
            // family. Running counts cover the whole DB. New jobs can
            // start between samples.
            let names = self
                .families
                .lock()
                .map_err(|_| BlobError::storage("family lock poisoned".into()))?;
            for family in names.iter() {
                let cf = self.family(family)?;
                for property in [MEM_TABLE_FLUSH_PENDING, COMPACTION_PENDING] {
                    let pending = self
                        .db
                        .property_int_value_cf(&cf, property)
                        .map_err(error)?;
                    if pending != Some(0) {
                        return Ok(pending);
                    }
                }
            }
            for property in [NUM_RUNNING_FLUSHES, NUM_RUNNING_COMPACTIONS] {
                match self.db.property_int_value(property).map_err(error)? {
                    Some(0) => (),
                    Some(_) => return Ok(Some(1)),
                    None => return Ok(None),
                }
            }
            return Ok(Some(0));
        }
        self.db.property_int_value(name).map_err(error)
    }
    /// Open or create with ordered writes and point-in-time WAL recovery.
    pub fn open(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, false, true, BlockLayout::Default)
    }

    /// Open or create; reject damaged WALs rather than salvaging a prefix.
    pub fn open_strict(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_strict_with_layout(path, durability, BlockLayout::Default)
    }

    /// Reopen without replacing a missing durable authority.
    pub fn open_existing_strict(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_existing_strict_with_layout(path, durability, BlockLayout::Default)
    }

    /// Open with strict WAL recovery and apply the layout to all families.
    pub fn open_strict_with_layout(
        path: &Path,
        durability: Durability,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, true, true, layout)
    }

    /// Reopen existing storage with strict recovery and an explicit layout.
    pub fn open_existing_strict_with_layout(
        path: &Path,
        durability: Durability,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, true, false, layout)
    }

    fn open_options(
        durability: Durability,
        recovery: DBRecoveryMode,
        create: bool,
    ) -> Result<(Options, WriteOptions), BlobError> {
        // Keep the existing buffer, cache and background-thread defaults.
        let mut options = strict()?;
        options.create_if_missing(create);
        options.set_wal_recovery_mode(recovery);
        let mut write = WriteOptions::default();
        write.set_sync(matches!(durability, Durability::Sync | Durability::Journal));
        write.disable_wal(durability == Durability::None);
        Ok((options, write))
    }

    fn open_with_recovery(
        path: &Path,
        durability: Durability,
        strict_wal: bool,
        create: bool,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        let path = std::path::absolute(path)
            .map_err(|error| BlobError::storage(format!("database absolute path: {error}")))?;
        let mode = if strict_wal {
            DBRecoveryMode::AbsoluteConsistency
        } else {
            DBRecoveryMode::PointInTime
        };
        let (options, write) = Self::open_options(durability, mode, create)?;
        let families = if path.join("CURRENT").try_exists()? {
            DB::list_cf(&options, &path).map_err(error)?
        } else {
            vec!["default".to_owned()]
        };
        let family_options = layout.family_options()?;
        let descriptors = families.iter().map(|name| (name, family_options.clone()));
        let db = DB::open_cf_with_opts(&options, &path, descriptors).map_err(error)?;
        Ok(Self {
            path,
            db,
            #[cfg(feature = "s3-sim")]
            cloud: None,
            family_options,
            families: Mutex::new(families),
            write,
            local: None,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
    }

    /// Install a synchronous observer around this database's batch writes.
    ///
    /// This test-only facility is intentionally per database, avoiding global
    /// state that could intercept unrelated writers. The observer runs inline
    /// on the calling thread and may rendezvous with a crash-test controller;
    /// a write cannot advance past a point until the observer returns.
    /// Concurrent writes may invoke the observer concurrently.
    #[cfg(feature = "test-hooks")]
    pub fn set_write_batch_observer<F>(&mut self, observer: F)
    where
        F: Fn(WriteBatchHookPoint) + Send + Sync + 'static,
    {
        self.write_batch_observer = Some(std::sync::Arc::new(observer));
    }

    /// Remove this database's batch-write observer.
    #[cfg(feature = "test-hooks")]
    pub fn clear_write_batch_observer(&mut self) {
        self.write_batch_observer = None;
    }

    #[cfg(feature = "test-hooks")]
    #[inline]
    fn observe_write_batch(&self, point: WriteBatchHookPoint) {
        if let Some(observer) = &self.write_batch_observer {
            observer(point);
        }
    }

    /// Hold files on the currently open generation until the guard is released.
    pub fn retain_files(self: &Arc<Self>) -> Result<FileRetention, BlobError> {
        self.db.disable_file_deletions().map_err(error)?;
        Ok(FileRetention(Some(Arc::clone(self))))
    }

    /// Flush all user and metadata families, waiting for their SST files.
    pub fn flush(&self) -> Result<(), BlobError> {
        let result = self.flushed().map(drop);
        #[cfg(feature = "s3-sim")]
        if let Some(lease) = &self.cloud {
            return result.inspect_err(|_| lease.fence());
        }
        result
    }

    fn flush_families(&self) -> Result<(), BlobError> {
        let mut options = FlushOptions::default();
        // The default probes every family for a predicted stall, even
        // empty ones. Wait for our SSTs, leaving backpressure to Write.
        options.set_allow_write_stall(true);
        options.set_wait(true);
        let names = self
            .families
            .lock()
            .map_err(|_| BlobError::storage("family lock poisoned".into()))?;
        let handles = names
            .iter()
            .map(|name| self.family(name))
            .collect::<Result<Vec<_>, _>>()?;
        self.db
            .flush_cfs_opt(&handles.iter().collect::<Vec<_>>(), &options)
            .map_err(error)
    }

    /// Estimated compressed SST bytes for a range in the default family.
    pub fn approximate_disk_size(&self, start: &[u8], end: &[u8]) -> Result<u64, BlobError> {
        self.approximate_disk_size_cf("default", start, end)
    }

    fn approximate_disk_size_cf(
        &self,
        family: &str,
        start: &[u8],
        end: &[u8],
    ) -> Result<u64, BlobError> {
        if start >= end {
            return Ok(0);
        }
        Ok(self
            .db
            .get_approximate_sizes_cf(&self.family(family)?, &[Range::new(start, end)])[0])
    }

    /// Lease a native snapshot, retaining the database for the lease's lifetime.
    pub fn snapshot(self: &Arc<Self>) -> Result<Snapshot, BlobError> {
        Ok(Snapshot {
            lease: SnapshotLease::new(Arc::clone(self), |owner| owner.db.snapshot()),
        })
    }

    /// Create a consistent native checkpoint at a nonexistent destination.
    pub fn checkpoint(&self, destination: &Path) -> Result<(), BlobError> {
        if self.local.is_some() {
            // Keep writes excluded from our synchronous atomic flush
            // through capture. Skip Checkpoint's second, default-options
            // flush, which can wait for compaction even on empty buffers.
            let _journal = self.flushed()?;
            return rocksdb::checkpoint::Checkpoint::new(&self.db)
                .and_then(|checkpoint| {
                    checkpoint.create_checkpoint_with_log_size(destination, u64::MAX)
                })
                .map_err(error);
        }
        #[cfg(feature = "s3-sim")]
        if let Some(lease) = &self.cloud {
            return mako_rocksdb_cloud::checkpoint_rows(&self.db, destination, &lease.metadata)
                .map_err(BlobError::from)
                .inspect_err(|_| lease.fence());
        }
        rocksdb::checkpoint::Checkpoint::new(&self.db)
            .and_then(|checkpoint| checkpoint.create_checkpoint(destination))
            .map_err(error)
    }

    /// Discover native families without creating or modifying a database.
    pub fn list_families(path: &Path) -> Result<Vec<String>, BlobError> {
        DB::list_cf(&options::database().map_err(error)?, path).map_err(error)
    }

    pub fn has_family(&self, name: &str) -> bool {
        self.db.cf_handle(name).is_some()
    }

    fn family(&self, name: &str) -> Result<Arc<BoundColumnFamily<'_>>, BlobError> {
        self.db
            .cf_handle(name)
            .ok_or_else(|| BlobError::corruption(format!("unknown family {name}")))
    }

    /// Serialize creation with flush so every family belongs to this generation.
    pub fn ensure_family(&self, name: &str) -> Result<(), BlobError> {
        self.ensure_family_with(name, &self.family_options)
    }

    fn ensure_family_with(&self, name: &str, options: &Options) -> Result<(), BlobError> {
        let _journal = if self.has_family(name) {
            None
        } else {
            self.before_flush()?
        };
        let mut families = self.families.lock().unwrap();
        if !self.has_family(name) {
            let result = self.db.create_cf(name, options);
            #[cfg(feature = "s3-sim")]
            if result.is_err() {
                if let Some(lease) = &self.cloud {
                    lease.fence();
                }
            }
            result.map_err(error)?;
            families.push(name.to_owned());
        }
        Ok(())
    }

    pub fn get_cf(&self, family: &str, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        self.db.get_cf(&self.family(family)?, key).map_err(error)
    }

    /// One atomic batch, including operations in different column families.
    pub fn write_families(&self, ops: &[(&str, BlobOp<'_>)]) -> Result<(), BlobError> {
        let mut batch = WriteBatch::default();
        for (name, op) in ops {
            let cf = self.family(name)?;
            match op {
                BlobOp::Put { key, val } => batch.put_cf(&cf, key, val),
                BlobOp::Delete { key } => batch.delete_cf(&cf, key),
            }
        }
        self.submit_batch(batch, ops.len())
    }

    /// The native batch drops an operation that its family refuses, such as a
    /// timestamped row in a plain family, and the C API does not say so. Never
    /// submit the rest of such a batch.
    fn submit_batch(&self, batch: WriteBatch, operations: usize) -> Result<(), BlobError> {
        if batch.len() != operations {
            return Err(BlobError::storage(format!(
                "native batch holds {} of {operations} operations",
                batch.len()
            )));
        }
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::BatchConstructed);
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::BeforeWrite);
        let result = match &self.local {
            Some(local) => local.write(self, batch),
            None => self.db.write_opt(batch, &self.write).map_err(error),
        };
        #[cfg(feature = "s3-sim")]
        if result.is_err() {
            if let Some(lease) = &self.cloud {
                lease.fence();
            }
        }
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::AfterWrite);
        result
    }
}

impl Blobs for RocksBlobs {
    /// Sum logical lengths of regular files immediately inside the database
    /// directory, including WAL, SST, MANIFEST and diagnostic files. This does
    /// not measure allocated filesystem blocks or recurse into subdirectories.
    /// Compaction may create or remove files during this observation.
    fn disk_usage_bytes(&self) -> Result<Option<u64>, BlobError> {
        let entries = std::fs::read_dir(&self.path)
            .map_err(|error| BlobError::storage(format!("database disk usage: {error}")))?;
        let mut bytes = 0_u64;
        for entry in entries {
            let entry = entry
                .map_err(|error| BlobError::storage(format!("database disk usage: {error}")))?;
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(BlobError::storage(format!("database disk usage: {error}")))
                }
            };
            if metadata.is_file() {
                bytes = bytes
                    .checked_add(metadata.len())
                    .ok_or_else(|| BlobError::storage("database disk usage overflow".into()))?;
            }
        }
        Ok(Some(bytes))
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        self.db.get(key).map_err(error)
    }

    fn write_batch(&self, ops: &[BlobOp<'_>]) -> Result<(), BlobError> {
        if ops.is_empty() {
            return Ok(());
        }
        let mut batch = WriteBatch::default();
        for op in ops {
            match op {
                BlobOp::Put { key, val } => batch.put(key, val),
                BlobOp::Delete { key } => batch.delete(key),
            }
        }
        self.submit_batch(batch, ops.len())
    }

    fn for_each_key(&self, f: &mut dyn FnMut(&[u8])) -> Result<(), BlobError> {
        self.for_each_entry(&mut |key, _| {
            f(key);
            Ok(())
        })
    }

    fn for_each_entry(&self, f: &mut EntryVisitor<'_>) -> Result<(), BlobError> {
        self.for_each_entry_from(b"", usize::MAX, &mut |key, value| {
            f(key, value)?;
            Ok(true)
        })
    }

    fn for_each_entry_from(
        &self,
        start: &[u8],
        max_entries: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        if max_entries == 0 {
            return Ok(());
        }
        let mut iterator = self.db.raw_iterator();
        iterator.seek(start);
        let mut visited = 0;
        while let Some((key, value)) = iterator.item() {
            visited += 1;
            if !visitor(key, value)? || visited == max_entries {
                break;
            }
            iterator.next();
        }
        iterator.status().map_err(error)
    }
}

// Upstream snapshots borrow DB. The safe ownership cell drops that borrow before
// the Arc owner, allowing transactions to retain snapshots after their DB handle
// is dropped without hand-written lifetime extension or raw pointers.
type NativeSnapshot<'a> = rocksdb::SnapshotWithThreadMode<'a, DB>;
self_cell::self_cell! {
    struct SnapshotLease {
        owner: Arc<RocksBlobs>,
        #[covariant]
        dependent: NativeSnapshot,
    }
}

pub struct Snapshot {
    lease: SnapshotLease,
}

impl Snapshot {
    /// Current physical size on this lease's generation, independent of MVCC.
    pub fn approximate_disk_size(&self, start: &[u8], end: &[u8]) -> Result<u64, BlobError> {
        self.lease.borrow_owner().approximate_disk_size(start, end)
    }

    pub fn approximate_disk_size_cf(
        &self,
        family: &str,
        start: &[u8],
        end: &[u8],
    ) -> Result<u64, BlobError> {
        self.lease
            .borrow_owner()
            .approximate_disk_size_cf(family, start, end)
    }

    /// Request compaction on this lease's generation without changing its view.
    pub fn compact_range_cf(
        &self,
        family: &str,
        start: &[u8],
        end: &[u8],
    ) -> Result<(), BlobError> {
        if start < end {
            let owner = self.lease.borrow_owner();
            let _manual = owner.before_compaction()?;
            let mut options = rocksdb::CompactOptions::default();
            options.set_allow_write_stall(true);
            owner
                .db
                .compact_range_cf_opt(&owner.family(family)?, Some(start), Some(end), &options);
        }
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        self.lease.borrow_dependent().get(key).map_err(error)
    }

    pub fn get_cf(&self, family: &str, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        let cf = self.lease.borrow_owner().family(family)?;
        self.lease
            .borrow_dependent()
            .get_cf(&cf, key)
            .map_err(error)
    }

    /// Visit `[start, end)` in either direction, stopping on limit or callback.
    pub fn scan(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        limit: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        self.scan_cf("default", start, end, reverse, limit, visitor)
    }

    pub fn scan_cf(
        &self,
        family: &str,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        limit: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        if limit == 0 || end.is_some_and(|end| end <= start) {
            return Ok(());
        }
        self.scan_cf_opt(
            family,
            (start, end),
            reverse,
            limit,
            |key, value, _| visitor(key, value),
            ReadOptions::default(),
        )
    }

    fn scan_cf_opt<E: From<BlobError>>(
        &self,
        family: &str,
        (start, end): (&[u8], Option<&[u8]>),
        reverse: bool,
        limit: usize,
        mut visitor: impl FnMut(
            &[u8],
            &[u8],
            &rocksdb::DBRawIteratorWithThreadMode<'_, DB>,
        ) -> Result<bool, E>,
        mut options: ReadOptions,
    ) -> Result<(), E> {
        let cf = self.lease.borrow_owner().family(family)?;
        // Bind the range before seeking. This lets RocksDB skip unrelated
        // blocks and makes reverse iteration start below the exclusive end.
        options.set_iterate_lower_bound(start);
        if let Some(end) = end {
            options.set_iterate_upper_bound(end);
        }
        let mut iterator = self
            .lease
            .borrow_dependent()
            .raw_iterator_cf_opt(&cf, options);
        if reverse {
            iterator.seek_to_last();
        } else {
            iterator.seek(start);
        }
        let mut visited = 0;
        while let Some((key, value)) = iterator.item() {
            visited += 1;
            if !visitor(key, value, &iterator)? || visited == limit {
                break;
            }
            if reverse {
                iterator.prev();
            } else {
                iterator.next();
            }
        }
        iterator.status().map_err(error)?;
        Ok(())
    }
}
