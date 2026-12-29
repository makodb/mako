//! Timestamped data families and plain application metadata in one atomic WAL batch.
//! User keys are passed to RocksDB without the trailing 16-byte timestamp.
use super::*;
use std::cmp::Ordering;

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

fn row_options(layout: BlockLayout) -> Result<Options, BlobError> {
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
        Self::inspect_rows_with(path, metadata, layout, strict())
    }

    /// Inspect a selected working generation under its controller lease.
    /// A crash can interrupt a fragmented final batch. The journal must
    /// authenticate the surviving prefix before writable recovery.
    pub fn inspect_working_rows(
        path: &Path,
        metadata: &str,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        let mut options = strict();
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
        Self::open_rows_with(
            path,
            metadata,
            durability,
            layout,
            create,
            DBRecoveryMode::AbsoluteConsistency,
        )
    }

    /// Use the same WAL policy as inspect_working_rows. Immutable images
    /// and unmanaged databases keep absolute consistency.
    pub fn reopen_working_rows(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::open_rows_with(
            path,
            metadata,
            durability,
            layout,
            false,
            DBRecoveryMode::TolerateCorruptedTailRecords,
        )
    }

    fn open_rows_with(
        path: &Path,
        metadata: &str,
        durability: Durability,
        layout: BlockLayout,
        create: bool,
        recovery: DBRecoveryMode,
    ) -> Result<Self, BlobError> {
        let path = std::path::absolute(path)?;
        let existing = path.join("CURRENT").try_exists()?;
        let (options, write) = Self::open_options(durability, recovery, create);
        let families = if existing {
            Self::inspection_families(&options, &path)?
        } else if create {
            vec!["default".to_owned()]
        } else {
            return Err(BlobError::corruption("missing row database".into()));
        };
        let plain = layout.family_options()?;
        let rows = row_options(layout)?;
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
        self.submit_batch(batch, ranges.len() + markers.len())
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
