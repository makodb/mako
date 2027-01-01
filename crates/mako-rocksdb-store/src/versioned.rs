//! Timestamped data families and plain application metadata in one atomic batch.
//! User keys are passed to RocksDB without the trailing 16-byte timestamp.
use super::*;
use rocksdb::{
    compaction_filter::{CompactionFilter, Decision},
    compaction_filter_factory::{CompactionFilterContext, CompactionFilterFactory},
};
use std::{cmp::Ordering, ffi::CStr, marker::PhantomData, time::Duration};

pub type Timestamp = [u8; 16];
/// The creation intent and every generation must name this same row ordering.
pub const COMPARATOR_NAME: &str = "mako.Hlc128BE.v1";
const WIDTH: usize = size_of::<Timestamp>();

fn parts(key: &[u8]) -> (&[u8], &[u8]) {
    // A callback across the C ABI must not unwind, even on a truncated key.
    key.split_at(key.len().saturating_sub(WIDTH))
}

fn compare(a: &[u8], b: &[u8]) -> Ordering {
    let (a, at) = parts(a);
    let (b, bt) = parts(b);
    a.cmp(b).then_with(|| bt.cmp(at))
}

fn compare_raw(a: &[u8], a_has_ts: bool, b: &[u8], b_has_ts: bool) -> Ordering {
    let a = if a_has_ts { parts(a).0 } else { a };
    let b = if b_has_ts { parts(b).0 } else { b };
    a.cmp(b)
}

fn at(time: Timestamp) -> ReadOptions {
    let mut options = ReadOptions::default();
    options.set_timestamp(time);
    options
}

pub struct Put<'a> {
    pub family: &'a str,
    pub key: &'a [u8],
    pub timestamp: Timestamp,
    pub value: &'a [u8],
}

/// Only the row codec can recognize a deletion. A previous bottommost
/// compaction must already have collapsed its history and zeroed the suffix.
/// A filter consulting the latest database low instead could run in a job
/// with an *older* low and expose the predecessor of an uncollapsed delete.
pub trait CollapsedRow: Send + Sync + 'static {
    fn is_delete(value: &[u8]) -> bool;
}
struct Filter<T>(PhantomData<T>);
impl<T: CollapsedRow> CompactionFilterFactory for Filter<T> {
    type Filter = Self;
    fn create(&mut self, _: CompactionFilterContext) -> Self {
        Self(PhantomData)
    }
    fn name(&self) -> &CStr {
        c"mako.CollapsedRowFactory"
    }
}
impl<T: CollapsedRow> CompactionFilter for Filter<T> {
    fn filter(&mut self, _: u32, key: &[u8], value: &[u8]) -> Decision {
        if key.ends_with(&[0; WIDTH]) && T::is_delete(value) {
            Decision::Remove
        } else {
            Decision::Keep
        }
    }
    fn name(&self) -> &CStr {
        c"mako.CollapsedRow"
    }
}

pub(super) fn row_options(layout: BlockLayout) -> Result<Options, BlobError> {
    let mut rows = layout.family_options()?;
    // Four versions fit a sequential skip in both directions. Longer
    // histories reseek early instead of walking every old timestamp.
    rows.set_max_sequential_skip_in_iterations(4);
    rows.set_comparator_with_ts(
        COMPARATOR_NAME,
        WIDTH,
        Box::new(compare),
        Box::new(<[u8]>::cmp),
        Box::new(compare_raw),
    );
    Ok(rows)
}

fn install_filter<T: CollapsedRow>(rows: &mut Options, period_seconds: u64) {
    rows.set_compaction_filter_factory(Filter::<T>(PhantomData));
    // With only L0 populated, periodic compaction rewrites each file
    // back into L0. Two overlapping runs could then hide a deleted row
    // forever. Let the leveled picker merge the pair, including on idle
    // databases. It can merge within L0 when the base level is large.
    rows.set_level_zero_file_num_compaction_trigger(2);
    // Let RocksDB select individual cold SSTs, including the last level.
    // Revisit files that retained a lease or a just-collapsed marker.
    rows.set_periodic_compaction_seconds(period_seconds);
}

/// Leave room for foreground writes between dirty families. The budget
/// bounds the extra wait for a whole hourly pass even on a busy database.
fn flush_delay(previous: Option<u64>, current: u64, remaining: &mut Duration) -> Option<Duration> {
    if remaining.is_zero() || previous.is_none_or(|seq| seq == current) {
        return None;
    }
    let gap = (*remaining).min(Duration::from_millis(100));
    *remaining -= gap;
    Some(gap)
}

fn open_error(cause: rocksdb::Error) -> BlobError {
    // RocksDB reports a comparator mismatch as InvalidArgument. Preserve
    // native I/O and contention failures for the recovery caller.
    if cause.kind() == rocksdb::ErrorKind::InvalidArgument {
        BlobError::corruption(format!(
            "cannot open timestamped Mako rows (plain RocksDB is unsupported): {cause}"
        ))
    } else {
        error(cause)
    }
}

fn descriptors<'a>(
    families: &'a [String],
    metadata: &'a str,
    plain: &'a Options,
    rows: &'a Options,
) -> impl Iterator<Item = (&'a String, Options)> + Clone {
    families.iter().map(move |name| {
        let opts = if name == metadata { plain } else { rows };
        (name, opts.clone())
    })
}

impl RocksBlobs {
    /// Validate existing comparators before creating even the control directory.
    pub fn check_rows(path: &Path, metadata: &str, layout: BlockLayout) -> Result<(), BlobError> {
        Self::inspect_rows(path, metadata, layout).map(drop)
    }

    /// Open a stopped row generation or immutable image read-only. Replay
    /// pending WAL batches in memory using the same families as the writer.
    pub fn inspect_rows(
        path: &Path,
        metadata: &str,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::inspect_rows_with(path, metadata, layout, strict()?)
    }

    /// Inspect a selected working generation under its controller lease.
    /// A crash can interrupt a fragmented final batch. The journal must
    /// authenticate the surviving prefix before writable recovery.
    pub fn inspect_working_rows(
        path: &Path,
        metadata: &str,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        let mut options = strict()?;
        options.set_wal_recovery_mode(DBRecoveryMode::TolerateCorruptedTailRecords);
        Self::inspect_rows_with(path, metadata, layout, options)
    }

    fn inspect_rows_with(
        path: &Path,
        metadata: &str,
        layout: BlockLayout,
        options: Options,
    ) -> Result<Self, BlobError> {
        let families = Self::inspection_families(&options, path)?;
        let plain = layout.family_options()?;
        let rows = row_options(layout)?;
        let db = DB::open_cf_with_opts_for_read_only(
            &options,
            path,
            descriptors(&families, metadata, &plain, &rows),
            false,
        )
        .map_err(open_error)?;
        Ok(Self::inspection(path, db, families))
    }

    /// Every family except application metadata uses the identical comparator.
    /// Check compatibility read-only first. A failed normal RocksDB open can
    /// otherwise leave a LOG in an incompatible database.
    pub fn open_rows(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
    ) -> Result<Self, BlobError> {
        Self::open_row_families(
            path,
            metadata,
            durability,
            layout,
            create,
            DBRecoveryMode::AbsoluteConsistency,
            |_| {},
        )
    }

    /// The caller holds the generation lease and has already checked the
    /// comparator and format using inspect_working_rows. Reuse that check
    /// instead of replaying the WAL through a second read-only open.
    pub fn reopen_working_rows<T: CollapsedRow>(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        inspected: &Self,
    ) -> Result<Self, BlobError> {
        if inspected.path != path || !inspected.has_family(metadata) {
            return Err(BlobError::corruption("inspected row generation changed".into()));
        }
        Self::open_row_families(
            path,
            metadata,
            durability,
            layout,
            false,
            DBRecoveryMode::TolerateCorruptedTailRecords,
            |rows| install_filter::<T>(rows, 24 * 60 * 60),
        )
    }

    pub fn open_rows_with_filter<T: CollapsedRow>(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
    ) -> Result<Self, BlobError> {
        Self::open_row_families(path, metadata, durability, layout, create, DBRecoveryMode::AbsoluteConsistency, |rows| install_filter::<T>(rows, 24 * 60 * 60))
    }

    fn open_row_families(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
        recovery: DBRecoveryMode,
        install: impl FnOnce(&mut Options),
    ) -> Result<Self, BlobError> {
        let path = std::path::absolute(path)?;
        let existing = path.join("CURRENT").try_exists()?;
        // Only reopen_working_rows accepts an inspected generation.
        let inspect = matches!(recovery, DBRecoveryMode::AbsoluteConsistency);
        let (mut options, write) = Self::open_options(durability, recovery, create)?;
        let local = (durability == Durability::Journal)
            .then(|| local::Rows::configure(&mut options))
            .transpose()?;
        let families = if existing {
            Self::inspection_families(&options, &path)?
        } else if create {
            vec!["default".to_owned()]
        } else {
            return Err(BlobError::corruption("missing row database".into()));
        };
        let mut plain = layout.family_options()?;
        let mut rows = row_options(layout)?;
        if local.is_some() {
            // Keep the flush gate independent of changes to RocksDB defaults.
            plain.set_write_buffer_size(local::Rows::FAMILY_BYTES);
            rows.set_write_buffer_size(local::Rows::FAMILY_BYTES);
        }
        install(&mut rows);
        let descriptors = descriptors(&families, metadata, &plain, &rows);
        if existing && inspect {
            DB::open_cf_with_opts_for_read_only(&options, &path, descriptors.clone(), false)
                .map_err(open_error)?;
        }
        let db = DB::open_cf_with_opts(&options, &path, descriptors).map_err(open_error)?;
        Ok(Self {
            path,
            db,
            #[cfg(feature = "s3-sim")]
            cloud: None,
            family_options: rows,
            families: Mutex::new(families),
            write,
            local,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
    }

    pub fn history_low(&self, family: &str) -> Result<Option<Timestamp>, BlobError> {
        let bytes = self
            .db
            .get_full_history_ts_low(&self.family(family)?)
            .map_err(error)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        bytes
            .try_into()
            .map(Some)
            .map_err(|_| BlobError::corruption("invalid RocksDB history low".into()))
    }

    /// The caller derives the low from a covered cutoff. This MANIFEST
    /// edit never switches memtables and needs no row lock.
    pub fn advance_history(&self, family: &str, low: Timestamp) -> Result<(), BlobError> {
        self.db
            .increase_full_history_ts_low(&self.family(family)?, low)
            .map_err(error)
    }

    pub fn row_families(&self, metadata: &str) -> Vec<String> {
        self.families
            .lock()
            .unwrap()
            .iter()
            .filter(|n| *n != metadata)
            .cloned()
            .collect()
    }

    /// Table names in the native manifest, relative to this generation.
    pub fn family_tables(&self, family: &str) -> Result<std::collections::BTreeSet<String>, BlobError> {
        self.db
            .live_files()
            .map_err(error)?
            .into_iter()
            .filter(|file| file.column_family_name == family)
            .map(|file| {
                table_name(&file.name)
                    .map(str::to_owned)
                    .ok_or_else(|| BlobError::corruption("invalid native table filename".into()))
            })
            .collect()
    }

    /// Local journal rows and receipts must be flushed atomically. Other
    /// stores drain dirty memtables one at a time, including metadata so
    /// an idle family need not keep a shared WAL live.
    pub fn flush_history(&self, metadata: &str) -> Result<(), BlobError> {
        if self.local.is_some() {
            return self.flush();
        }
        let mut options = FlushOptions::default();
        options.set_allow_write_stall(true);
        options.set_wait(true);
        let rows = self.row_families(metadata);
        let mut start = None;
        let mut remaining = Duration::from_secs(1);
        for name in rows.iter().map(String::as_str).chain([metadata]) {
            let cf = self.family(name)?;
            if self
                .db
                .property_int_value_cf(&cf, rocksdb::properties::NUM_ENTRIES_ACTIVE_MEM_TABLE)
                .map_err(error)?
                != Some(0)
            {
                let sequence = self.db.latest_sequence_number();
                start = Some(
                    if let Some(gap) = flush_delay(start, sequence, &mut remaining) {
                        std::thread::sleep(gap);
                        self.db.latest_sequence_number()
                    } else {
                        sequence
                    },
                );
                self.db.flush_cf_opt(&cf, &options).map_err(error)?;
            }
        }
        Ok(())
    }

    /// The per-family MANIFEST edits cannot join the application batch.
    pub fn sync_wal(&self) -> Result<(), BlobError> {
        if self.local.is_some() {
            return self.flush();
        }
        self.db.flush_wal(true).map_err(error)
    }

    /// Revisit cold bottommost files too. The second pass sees the collapsed
    /// markers produced by the first. Native manual compaction returns void.
    pub fn compact_history(&self, family: &str) -> Result<(), BlobError> {
        self.compact_history_bounds(family, None, None)
    }

    fn compact_history_bounds(
        &self,
        family: &str,
        start: Option<&[u8]>,
        end: Option<&[u8]>,
    ) -> Result<(), BlobError> {
        let _manual = self.before_compaction()?;
        let cf = self.family(family)?;
        let mut options = rocksdb::CompactOptions::default();
        options.set_allow_write_stall(true);
        options.set_bottommost_level_compaction(rocksdb::BottommostLevelCompaction::Force);
        for _ in 0..2 {
            self.db.compact_range_cf_opt(&cf, start, end, &options);
        }
        Ok(())
    }

    pub fn ensure_metadata(&self, name: &str, layout: BlockLayout) -> Result<(), BlobError> {
        let mut options = layout.family_options()?;
        if self.local.is_some() {
            options.set_write_buffer_size(local::Rows::FAMILY_BYTES);
        }
        self.ensure_family_with(name, &options)
    }

    /// Include tombstones and all physical user families, even a family
    /// that is not mentioned by a caller's requested logical catalog.
    pub fn has_rows(self: &Arc<Self>, metadata: &str) -> Result<bool, BlobError> {
        let families = self.families.lock().unwrap().clone();
        let snapshot = self.snapshot()?;
        for name in families.iter().filter(|name| *name != metadata) {
            let mut found = false;
            snapshot.scan_at::<BlobError>(
                name,
                (b"", None),
                false,
                [u8::MAX; WIDTH],
                |_, _, _| {
                    found = true;
                    Ok(false)
                },
            )?;
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Read the head during serialized apply without acquiring a second snapshot.
    pub fn read_at<T>(
        &self,
        family: &str,
        key: &[u8],
        time: Timestamp,
        read: impl FnOnce(Option<&[u8]>) -> T,
    ) -> Result<T, BlobError> {
        let bytes = self
            .db
            .get_pinned_cf_opt(&self.family(family)?, key, &at(time))
            .map_err(error)?;
        Ok(read(bytes.as_deref()))
    }

    /// Only for the plain metadata family. Publish each range tombstone
    /// together with the new boundary so recovery sees the entire transition.
    pub fn prune_metadata(
        &self,
        metadata: &str,
        ranges: &[(&[u8], &[u8])],
        markers: &[(&[u8], &[u8])],
    ) -> Result<(), BlobError> {
        let cf = self.family(metadata)?;
        let mut batch = WriteBatch::default();
        for (from, to) in ranges {
            batch.delete_range_cf(&cf, from, to);
        }
        for (key, value) in markers {
            batch.put_cf(&cf, key, value);
        }
        self.submit_batch(batch, ranges.len() + markers.len())?;
        self.flush_local(false)
    }

    /// Logical deletions are puts too. The caller includes their row header.
    pub fn write_versioned(
        &self,
        puts: &[Put<'_>],
        metadata: &str,
        ops: &[BlobOp<'_>],
    ) -> Result<(), BlobError> {
        let mut batch = WriteBatch::default();
        for put in puts {
            let family = self.family(put.family)?;
            batch.put_cf_with_ts(&family, put.key, put.timestamp, put.value);
        }
        let operations = puts.len() + ops.len();
        if ops.is_empty() {
            return self.submit_batch(batch, operations);
        }
        let cf = self.family(metadata)?;
        for op in ops {
            match op {
                BlobOp::Put { key, val } => batch.put_cf(&cf, key, val),
                BlobOp::Delete { key } => batch.delete_cf(&cf, key),
            }
        }
        self.submit_batch(batch, operations)
    }
}

pub(super) fn history_options() -> ReadOptions {
    let mut options = at([255; WIDTH]);
    options.set_iter_start_ts([0; WIDTH]);
    options
}

pub(super) fn history_key(internal: &[u8]) -> Result<(&[u8], &Timestamp), BlobError> {
    let len = internal
        .len()
        .checked_sub(WIDTH + 8)
        .ok_or_else(|| BlobError::corruption("short timestamped internal key".into()))?;
    Ok((
        &internal[..len],
        internal[len..len + WIDTH].try_into().unwrap(),
    ))
}

fn table_name(name: &str) -> Option<&str> {
    let name = name.strip_prefix('/').unwrap_or(name);
    (name.ends_with(".sst") && !name.contains('/')).then_some(name)
}

impl Snapshot {
    /// A snapshot can be compared by its SSTs only if they contain *all*
    /// its rows. In particular a read-only open may have replayed a WAL.
    fn row_tables(&self, metadata: &str) -> Option<Vec<rocksdb::LiveFile>> {
        let store = self.lease.borrow_owner();
        #[cfg(feature = "s3-sim")]
        if store.cloud.is_some() {
            return None;
        }
        for family in store.row_families(metadata) {
            let cf = store.family(&family).ok()?;
            for property in [
                rocksdb::properties::NUM_ENTRIES_ACTIVE_MEM_TABLE,
                rocksdb::properties::NUM_IMMUTABLE_MEM_TABLE,
            ] {
                if store.db.property_int_value_cf(&cf, property).ok()? != Some(0) {
                    return None;
                }
            }
        }
        let mut files = store.db.live_files().ok()?;
        // A writer racing any of the observations may have flushed entries
        // above the pinned view. Fall back to iterating the snapshot.
        if store.db.latest_sequence_number() != self.lease.borrow_dependent().sequence_number() {
            return None;
        }
        files.retain(|file| file.column_family_name != metadata);
        Some(files)
    }

    /// Sufficient evidence for a freshly frozen copy. A rename, copy,
    /// compaction or inaccessible table falls back to a logical comparison.
    pub fn linked_row_tables(
        &self,
        other: &Self,
        metadata: &str,
    ) -> Option<std::collections::BTreeSet<String>> {
        use std::os::unix::fs::MetadataExt;
        let left = self.row_tables(metadata)?;
        let right = other.row_tables(metadata)?;
        let same = left.len() == right.len()
            && left.iter().zip(right).all(|(a, b)| {
                if a.column_family_name != b.column_family_name
                    || a.name != b.name
                    || a.level != b.level
                    || a.size != b.size
                {
                    return false;
                }
                let Some(name) = table_name(&a.name) else { return false };
                // The image retains its link while a live compaction may
                // unlink the working name. Never rely on a saved inode.
                let stat = |view: &Self| {
                    std::fs::symlink_metadata(view.lease.borrow_owner().path.join(name))
                };
                let (Ok(x), Ok(y)) = (stat(self), stat(other)) else { return false };
                x.is_file() && y.is_file() && x.nlink() > 1 && y.nlink() > 1
                    && x.len() == a.size as u64 && y.len() == x.len()
                    && x.dev() == y.dev() && x.ino() == y.ino()
            });
        if !same {
            return None;
        }
        left.iter().map(|f| table_name(&f.name).map(str::to_owned)).collect()
    }

    /// Request both passes on the same leased generation as the estimate.
    pub fn compact_history_range(
        &self,
        family: &str,
        start: &[u8],
        end: &[u8],
    ) -> Result<(), BlobError> {
        if start < end {
            self.lease
                .borrow_owner()
                .compact_history_bounds(family, Some(start), Some(end))?;
        }
        Ok(())
    }

    pub fn read_at<T>(
        &self,
        family: &str,
        key: &[u8],
        time: Timestamp,
        read: impl FnOnce(Option<&[u8]>) -> T,
    ) -> Result<T, BlobError> {
        let cf = self.lease.borrow_owner().family(family)?;
        let bytes = self
            .lease
            .borrow_dependent()
            .get_pinned_cf_opt(&cf, key, at(time))
            .map_err(error)?;
        Ok(read(bytes.as_deref()))
    }

    /// Only the newest visible version is visited. The caller counts live
    /// values after decoding the logical tombstone and stops the visitor.
    pub fn scan_at<E: From<BlobError>>(
        &self,
        family: &str,
        (start, end): (&[u8], Option<&[u8]>),
        reverse: bool,
        time: Timestamp,
        mut visitor: impl FnMut(&[u8], &[u8], &[u8]) -> Result<bool, E>,
    ) -> Result<(), E> {
        if end.is_some_and(|end| end <= start) {
            return Ok(());
        }
        self.scan_cf_opt(
            family,
            (start, end),
            reverse,
            usize::MAX,
            |key, value, iter| {
                let ts = iter
                    .timestamp()
                    .ok_or_else(|| BlobError::corruption("missing timestamp".into()))?;
                visitor(key, value, ts)
            },
            at(time),
        )
    }

    /// Timestamp-range mode returns each visible version, with the timestamp
    /// and the 8-byte sequence/type trailer still attached to the user key.
    pub fn scan_versions<E: From<BlobError>>(
        &self,
        family: &str,
        start: &[u8],
        end: Option<&[u8]>,
        mut visitor: impl FnMut(&[u8], &[u8], &[u8]) -> Result<bool, E>,
    ) -> Result<(), E> {
        self.scan_cf_opt(
            family,
            (start, end),
            false,
            usize::MAX,
            |internal, value, _| {
                let (key, timestamp) = history_key(internal)?;
                visitor(key, value, timestamp)
            },
            history_options(),
        )
    }
}

#[cfg(test)]
mod compaction_tests;

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn only_identical_tables_covering_both_snapshots_can_replace_a_row_scan() {
        let root = std::env::temp_dir().join(format!("mako-link-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let live = Arc::new(RocksBlobs::open_rows(
            &root.join("live"), "meta", Durability::Sync, BlockLayout::Default, true,
        ).unwrap());
        let write = |t: u128| {
            live.write_versioned(
                &[Put {
                    family: "default", key: b"row", value: b"value", timestamp: t.to_be_bytes(),
                }],
                "meta", &[],
            ).unwrap();
        };
        write(1);
        live.flush().unwrap();
        let image = root.join("image");
        live.checkpoint(&image).unwrap();
        let inspect = |path: &Path| {
            Arc::new(RocksBlobs::inspect_rows(path, "meta", BlockLayout::Default).unwrap())
                .snapshot().unwrap()
        };
        assert_eq!(live.family_tables("default").unwrap().len(), 1);
        let before = live.snapshot().unwrap();
        let frozen = inspect(&image);
        assert_eq!(before.linked_row_tables(&frozen, "meta").unwrap(), live.family_tables("default").unwrap());

        let copy = root.join("copy");
        std::fs::create_dir(&copy).unwrap();
        for file in std::fs::read_dir(&image).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), copy.join(file.file_name())).unwrap();
        }
        assert!(before.linked_row_tables(&inspect(&copy), "meta").is_none());
        write(2);
        // The old snapshot no longer describes the latest sequence. The
        // new snapshot includes a memtable missing from the file list.
        assert!(before.linked_row_tables(&frozen, "meta").is_none());
        assert!(live.snapshot().unwrap().linked_row_tables(&frozen, "meta").is_none());
        live.flush().unwrap();
        assert!(live.snapshot().unwrap().linked_row_tables(&frozen, "meta").is_none());
        drop((before, frozen, live));
        std::fs::remove_dir_all(root).unwrap();
    }

    struct Tagged;
    impl CollapsedRow for Tagged {
        fn is_delete(bytes: &[u8]) -> bool {
            bytes == b"delete"
        }
    }

    #[test]
    fn idle_periodic_compactions_remove_a_collapsed_marker_and_keep_the_anchor() {
        let root = std::env::temp_dir().join(format!(
            "mako-cold-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Arc::new(
            RocksBlobs::open_row_families(
                &root,
                "meta",
                Durability::Sync,
                BlockLayout::Default,
                true,
                DBRecoveryMode::AbsoluteConsistency,
                |rows| install_filter::<Tagged>(rows, 1),
            )
            .unwrap(),
        );
        let put = |key, value, t: u128| Put {
            family: "default",
            key,
            value,
            timestamp: t.to_be_bytes(),
        };
        db.write_versioned(
            &[
                put(b"a", b"first", 1),
                put(b"b", b"first", 1),
                put(b"a", b"delete", 2),
                put(b"b", b"last", 2),
            ],
            "meta",
            &[],
        )
        .unwrap();
        db.flush().unwrap();
        db.advance_history("default", 3u128.to_be_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let mut entries = Vec::new();
            db.snapshot()
                .unwrap()
                .scan_versions::<BlobError>("default", b"", None, |k, v, t| {
                    entries.push((k.to_vec(), v.to_vec(), t.to_vec()));
                    Ok(true)
                })
                .unwrap();
            assert!(entries.iter().any(|(k, v, _)| k == b"b" && v == b"last"));
            if entries.len() == 1 {
                assert_eq!(entries[0].2, vec![0; WIDTH]);
                break;
            }
            assert!(Instant::now() < deadline, "cold entries: {entries:?}");
            std::thread::sleep(Duration::from_millis(200));
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn idle_separately_flushed_delete_reclaims_both_ssts() {
        let root = std::env::temp_dir().join(format!(
            "mako-cold-two-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Arc::new(
            RocksBlobs::open_row_families(
                &root,
                "meta",
                Durability::Sync,
                BlockLayout::Default,
                true,
                DBRecoveryMode::AbsoluteConsistency,
                |rows| {
                    install_filter::<Tagged>(rows, 1);
                    // Observe both flushes before letting the picker run.
                    rows.set_disable_auto_compactions(true);
                },
            )
            .unwrap(),
        );
        for (t, value) in [(10u128, b"old".as_slice()), (20, b"delete")] {
            db.write_versioned(
                &[Put {
                    family: "default",
                    key: b"k",
                    value,
                    timestamp: t.to_be_bytes(),
                }],
                "meta",
                &[],
            )
            .unwrap();
            db.advance_history("default", (t + 1).to_be_bytes())
                .unwrap();
            db.flush().unwrap();
        }
        let files = || {
            db.db
                .live_files()
                .unwrap()
                .into_iter()
                .map(|f| (f.name, f.level, f.num_entries))
                .collect::<Vec<_>>()
        };
        let initial = files();
        assert_eq!(initial.len(), 2);
        assert!(initial
            .iter()
            .all(|(_, level, entries)| (*level, *entries) == (0, 1)));
        let versions = || {
            let mut entries = Vec::new();
            db.snapshot()
                .unwrap()
                .scan_versions::<BlobError>("default", b"", None, |k, v, t| {
                    assert_eq!(k, b"k");
                    entries.push((v.to_vec(), u128::from_be_bytes(t.try_into().unwrap())));
                    Ok(true)
                })
                .unwrap();
            entries
        };
        assert_eq!(
            versions(),
            [(b"delete".to_vec(), 20), (b"old".to_vec(), 10)]
        );
        db.db
            .set_options_cf(
                &db.family("default").unwrap(),
                &[("disable_auto_compactions", "false")],
            )
            .unwrap();

        // No more writes or manual compaction. Check physical entries and
        // live files, since the absence observed via Get alone proves neither.
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut previous = initial;
        let mut changes = 0;
        loop {
            let entries = versions();
            let live = files();
            if live != previous {
                changes += 1;
                previous = live;
            }
            if entries.is_empty() && previous.is_empty() {
                break;
            }
            assert!(entries.first().is_none_or(|(v, _)| v == b"delete"));
            assert!(
                Instant::now() < deadline,
                "after {changes} file changes: {previous:?}, entries {entries:?}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hourly_flush_only_pauses_for_foreground_writes_with_one_budget_per_pass() {
        let mut budget = Duration::from_secs(1);
        assert_eq!(flush_delay(None, 100, &mut budget), None);
        for _ in 0..32 {
            assert_eq!(flush_delay(Some(100), 100, &mut budget), None);
        }
        assert_eq!(budget, Duration::from_secs(1));
        let pauses: Vec<_> = (100..132)
            .filter_map(|seq| flush_delay(Some(seq), seq + 1, &mut budget))
            .collect();
        assert_eq!(pauses, [Duration::from_millis(100); 10]);
        assert_eq!(budget, Duration::ZERO);
    }

    #[test]
    fn two_tiny_overlapping_flushes_leave_the_large_base_file_alone() {
        let root = std::env::temp_dir().join(format!(
            "mako-large-base-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = RocksBlobs::open_rows_with_filter::<Tagged>(
            &root,
            "meta",
            Durability::Sync,
            BlockLayout::Default,
            true,
        )
        .unwrap();
        let keys: Vec<_> = (0..1024u32).map(u32::to_be_bytes).collect();
        let mut bytes = vec![0; keys.len() * 2048];
        let mut word = 12345u64;
        for chunk in bytes.chunks_exact_mut(8) {
            word ^= word << 13;
            word ^= word >> 7;
            word ^= word << 17;
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        let puts: Vec<_> = keys
            .iter()
            .zip(bytes.chunks_exact(2048))
            .map(|(key, value)| Put {
                family: "default",
                key,
                value,
                timestamp: 1u128.to_be_bytes(),
            })
            .collect();
        db.write_versioned(&puts, "meta", &[]).unwrap();
        db.flush().unwrap();
        // Build the base. All compactions after this point are automatic.
        db.compact_history("default").unwrap();
        let files = db.db.live_files().unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        let base = &files[0];
        assert!(base.size > 1024 * 1024 && base.level > 0, "{base:?}");
        for (t, value) in [(10u128, b"old".as_slice()), (20, b"delete")] {
            db.write_versioned(
                &[Put {
                    family: "default",
                    key: &keys[512],
                    value,
                    timestamp: t.to_be_bytes(),
                }],
                "meta",
                &[],
            )
            .unwrap();
            db.advance_history("default", (t + 1).to_be_bytes())
                .unwrap();
            db.flush().unwrap();
        }
        let mut wait = rocksdb::WaitForCompactOptions::default();
        wait.set_timeout(45_000_000);
        db.db.wait_for_compact(&wait).unwrap();
        let files = db.db.live_files().unwrap();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(
            files
                .iter()
                .any(|f| f.name == base.name && f.size == base.size),
            "{files:?}"
        );
        let tiny = files.iter().find(|f| f.level == 0).unwrap();
        assert!(tiny.size < base.size / 20, "{files:?}");
        eprintln!(
            "unchanged base {} bytes, merged L0 {} bytes",
            base.size, tiny.size
        );
        db.read_at("default", &keys[512], 21u128.to_be_bytes(), |v| {
            assert_eq!(v, Some(b"delete".as_slice()));
        })
        .unwrap();
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn timestamp_comparator_handles_raw_and_suffixed_binary_keys() {
        for a in [b"".as_slice(), b"\0", b"a", b"a\0", b"a\xff", &[255; 32]] {
            for b in [b"".as_slice(), b"a", b"a\0\0", b"z", &[255; 32]] {
                let first = [a, &[0; WIDTH]].concat();
                let second = [b, &[255; WIDTH]].concat();
                assert_eq!(compare(&first, &second), a.cmp(b).then(Ordering::Greater));
                assert_eq!(compare(&second, &first), b.cmp(a).then(Ordering::Less));
                assert_eq!(compare(&first, &first), Ordering::Equal);
                assert_eq!(compare_raw(&first, true, b, false), a.cmp(b));
                assert_eq!(compare_raw(a, false, &second, true), a.cmp(b));
                assert_eq!(compare_raw(&first, true, &second, true), a.cmp(b));
                assert_eq!(compare_raw(a, false, b, false), a.cmp(b));
            }
        }
    }
}
