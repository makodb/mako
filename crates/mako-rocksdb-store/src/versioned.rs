//! Timestamped data families and plain application metadata in one atomic WAL batch.
//! User keys are passed to RocksDB without the trailing 16-byte timestamp.
use super::*;
use rocksdb::{
    compaction_filter::{CompactionFilter, Decision},
    compaction_filter_factory::{CompactionFilterContext, CompactionFilterFactory},
};
use std::{cmp::Ordering, ffi::CStr, marker::PhantomData};

pub type Timestamp = [u8; 16];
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

fn row_options(layout: BlockLayout) -> Result<Options, BlobError> {
    let mut rows = layout.family_options()?;
    // Four versions fit a sequential skip in both directions. Longer
    // histories reseek early instead of walking every old timestamp.
    rows.set_max_sequential_skip_in_iterations(4);
    rows.set_comparator_with_ts(
        "mako.Hlc128BE.v1",
        WIDTH,
        Box::new(compare),
        Box::new(<[u8]>::cmp),
        Box::new(compare_raw),
    );
    Ok(rows)
}

fn install_filter<T: CollapsedRow>(rows: &mut Options, period_seconds: u64) {
    rows.set_compaction_filter_factory(Filter::<T>(PhantomData));
    // Let RocksDB select individual cold SSTs, including the last level.
    // Revisit files that retained a lease or a just-collapsed marker.
    rows.set_periodic_compaction_seconds(period_seconds);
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
        let options = strict();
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
        Self::open_row_families(path, metadata, durability, layout, create, |_| {})
    }

    pub fn open_rows_with_filter<T: CollapsedRow>(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
    ) -> Result<Self, BlobError> {
        Self::open_row_families(path, metadata, durability, layout, create, |rows| {
            install_filter::<T>(rows, 24 * 60 * 60);
        })
    }

    fn open_row_families(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
        install: impl FnOnce(&mut Options),
    ) -> Result<Self, BlobError> {
        let path = std::path::absolute(path)?;
        let existing = path.join("CURRENT").try_exists()?;
        let (options, write) = Self::open_options(durability, true, create);
        let families = if existing {
            Self::inspection_families(&options, &path)?
        } else if create {
            vec!["default".to_owned()]
        } else {
            return Err(BlobError::corruption("missing row database".into()));
        };
        let plain = layout.family_options()?;
        let mut rows = row_options(layout)?;
        install(&mut rows);
        let descriptors = descriptors(&families, metadata, &plain, &rows);
        if existing {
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

    /// The per-family MANIFEST edits cannot join the application batch.
    pub fn sync_wal(&self) -> Result<(), BlobError> {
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
        let cf = self.family(family)?;
        let mut options = rocksdb::CompactOptions::default();
        options.set_bottommost_level_compaction(rocksdb::BottommostLevelCompaction::Force);
        for _ in 0..2 {
            self.db.compact_range_cf_opt(&cf, start, end, &options);
        }
        Ok(())
    }

    pub fn ensure_metadata(&self, name: &str, layout: BlockLayout) -> Result<(), BlobError> {
        self.ensure_family_with(name, &layout.family_options()?)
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

impl Snapshot {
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
        let mut options = at([255; WIDTH]);
        options.set_iter_start_ts([0; WIDTH]);
        self.scan_cf_opt(
            family,
            (start, end),
            false,
            usize::MAX,
            |internal, value, _| {
                let len = internal.len().checked_sub(WIDTH + 8).ok_or_else(|| {
                    BlobError::corruption("short timestamped internal key".into())
                })?;
                visitor(&internal[..len], value, &internal[len..len + WIDTH])
            },
            options,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_periodic_compactions_remove_a_collapsed_marker_and_keep_the_anchor() {
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
        struct Tagged;
        impl CollapsedRow for Tagged {
            fn is_delete(bytes: &[u8]) -> bool {
                bytes == b"delete"
            }
        }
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
