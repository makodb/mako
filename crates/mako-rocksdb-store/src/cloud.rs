//! Simulation-only working generations. One random remote namespace per import.
//! A process exit that skipped Drop leaves a durable fence for offline rebuild.
use super::*;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "test-hooks")]
use crate::adoption_crash_point as cut;
#[cfg(not(feature = "test-hooks"))]
fn cut(_: &str) {}

fn io(e: std::io::Error) -> BlobError {
    std::io::Error::new(e.kind(), format!("cloud generation: {e}")).into()
}
fn required(e: std::io::Error) -> BlobError {
    if e.kind() == std::io::ErrorKind::NotFound {
        BlobError::corruption(format!("missing required cloud generation file: {e}"))
    } else {
        io(e)
    }
}
fn sync(dir: &Path) -> Result<(), BlobError> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(io)
}

fn mark_dirty(path: &Path) -> Result<(), BlobError> {
    let file = File::create_new(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            BlobError::storage("cloud writer not clean, rebuild required".into())
        } else {
            io(e)
        }
    })?;
    let parent = path.parent().unwrap();
    cut("cloud-fence-created");
    if let Err(e) = file.sync_all().map_err(io).and_then(|()| {
        cut("cloud-fence-file");
        sync(parent)
    }) {
        // We still hold the lease and have not opened a writer. Only undo
        // our own, exclusively created fence. Keep any earlier fence intact.
        if fs::remove_file(path).is_ok() {
            let _ = sync(parent);
        }
        return Err(e);
    }
    Ok(())
}

pub(super) struct Lease {
    _lock: File,
    dirty: PathBuf,
    pub(super) metadata: String,
    failed: AtomicBool,
}

impl Lease {
    pub(super) fn fence(&self) {
        self.failed.store(true, Ordering::Release);
    }
    fn acquire(
        path: &Path,
        scope: &Simulator,
        fresh: bool,
        metadata: &str,
    ) -> Result<Self, BlobError> {
        let location = path.with_extension("location");
        let lease = path.with_extension("lease");
        let dirty = path.with_extension("dirty");
        let file = File::options()
            .write(true)
            .read(true)
            .create_new(fresh)
            .open(lease)
            .map_err(|e| if fresh { io(e) } else { required(e) })?;
        file.try_lock().map_err(|e| io(e.into()))?;
        if path.with_extension("retired").try_exists().map_err(io)? {
            return Err(BlobError::corruption("cloud generation retired".into()));
        }
        if fresh {
            cut("cloud-lease");
            let mut f = File::create_new(&location).map_err(io)?;
            cut("cloud-location-created");
            f.write_all(scope.identity().as_bytes()).map_err(io)?;
            cut("cloud-location-written");
            f.sync_all().map_err(io)?;
            cut("cloud-location");
        } else if fs::read_to_string(&location).map_err(required)? != scope.identity()
            || !fs::metadata(path.join("CURRENT"))
                .map_err(required)?
                .is_file()
            || !fs::metadata(path.join("IDENTITY"))
                .map_err(required)?
                .is_file()
        {
            return Err(BlobError::corruption(
                "cloud location or generation identity mismatch".into(),
            ));
        }
        mark_dirty(&dirty)?;
        cut("cloud-dirty");
        Ok(Self {
            _lock: file,
            dirty,
            metadata: metadata.to_owned(),
            failed: AtomicBool::new(true),
        })
    }
}

#[test]
fn writer_lease_is_read_write_on_creation_and_reopen() {
    use std::os::fd::AsRawFd;

    let root = std::env::temp_dir().join(format!("mako-lease-{}", std::process::id()));
    let path = root.join("generation");
    let scope = Simulator::new(1, "test", "lease").unwrap();
    fs::create_dir(&root).unwrap();
    fs::create_dir(&path).unwrap();
    File::create_new(path.join("CURRENT")).unwrap();
    File::create_new(path.join("IDENTITY")).unwrap();
    // Keep the adapter audit's direct call unique to production.
    let acquire = Lease::acquire;
    for fresh in [true, false] {
        let lease = acquire(&path, &scope, fresh, "meta").unwrap();
        let fd = lease._lock.as_raw_fd();
        let info = fs::read_to_string(format!("/proc/self/fdinfo/{fd}")).unwrap();
        let flags = info.lines().find_map(|s| s.strip_prefix("flags:")).unwrap();
        // Linux O_ACCMODE is 3 and O_RDWR is 2.
        assert_eq!(u32::from_str_radix(flags.trim(), 8).unwrap() & 3, 2);
        lease.failed.store(false, Ordering::Release);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn dirty_marker_creation_error_allows_retry_and_preserves_an_existing_fence() {
    let parent = std::env::temp_dir().join(format!("mako-dirty-{}", std::process::id()));
    let path = parent.join("generation.dirty");
    let error = mark_dirty(&path).unwrap_err();
    assert!(!error.is_corruption() && !error.0.contains("rebuild"));
    fs::create_dir(&parent).unwrap();
    mark_dirty(&path).unwrap();
    fs::write(&path, b"previous writer").unwrap();
    assert!(mark_dirty(&path)
        .unwrap_err()
        .0
        .contains("rebuild required"));
    assert_eq!(fs::read(&path).unwrap(), b"previous writer");
    fs::remove_file(path).unwrap();
    fs::remove_dir(parent).unwrap();
}
impl Drop for Lease {
    fn drop(&mut self) {
        if !self.failed.load(Ordering::Acquire)
            && !std::thread::panicking()
            && fs::remove_file(&self.dirty).is_ok()
        {
            cut("cloud-fence-removed");
            let _ = sync(self.dirty.parent().unwrap());
        }
    }
}

impl Drop for RocksBlobs {
    fn drop(&mut self) {
        if let Some(lease) = &self.cloud {
            if self.flush_families().is_err()
                || !matches!(
                    self.db.property_int_value("rocksdb.background-errors"),
                    Ok(Some(0))
                )
            {
                lease.fence();
            }
        }
    }
}

#[derive(PartialEq)]
struct Entry {
    key: Vec<u8>,
    time: Option<versioned::Timestamp>,
    value: Box<[u8]>,
}

fn family_options(name: &str, metadata: &str, rows: &Options) -> Options {
    if name == metadata {
        Options::default()
    } else {
        rows.clone()
    }
}

impl RocksBlobs {
    // Retain every timestamp and logical deletion. Native sequence numbers
    // only order writes inside one RocksDB and change when copying a prefix.
    fn entries(
        &self,
        family: &str,
        metadata: &str,
    ) -> Result<impl Iterator<Item = Result<Entry, BlobError>> + '_, BlobError> {
        let timestamped = family != metadata;
        let options = if timestamped {
            versioned::history_options()
        } else {
            ReadOptions::default()
        };
        let cf = self.family(family)?;
        Ok(self
            .db
            .iterator_cf_opt(&cf, options, rocksdb::IteratorMode::Start)
            .map(move |row| {
                let (key, value) = row.map_err(error)?;
                let mut key = key.into_vec();
                let time = if timestamped {
                    let (user, time) = versioned::history_key(&key)?;
                    let time = *time;
                    key.truncate(user.len());
                    Some(time)
                } else {
                    None
                };
                Ok(Entry { key, time, value })
            }))
    }

    /// The caller owns a private copy of the local control files and WAL.
    /// Manifest refresh must never touch the selected generation on refusal.
    pub fn inspect_s3(path: &Path, scope: &Simulator, metadata: &str) -> Result<Self, BlobError> {
        let rows = versioned::row_options(BlockLayout::Default)?;
        let (db, families) = scope
            .inspect_with_options(path, strict()?, |name| {
                family_options(name, metadata, &rows)
            })
            .map_err(BlobError::from)?;
        Ok(Self::inspection(path, db, families))
    }

    fn open_cloud(
        root: &Path,
        name: &str,
        base: &Simulator,
        metadata: &str,
        fresh: bool,
    ) -> Result<Self, BlobError> {
        if name.len() != 35
            || !name.starts_with("s3-")
            || !name[3..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(BlobError::corruption("invalid cloud generation".into()));
        }
        let scope = base.child(name).map_err(BlobError::corruption)?;
        let path = root.join(name);
        let lease = Lease::acquire(&path, &scope, fresh, metadata)?;
        let rows = versioned::row_options(BlockLayout::Default)?;
        let (db, names) = scope
            .open_with_options(&path, strict()?, fresh, |name| {
                family_options(name, metadata, &rows)
            })
            .map_err(BlobError::from)?;
        let mut write = WriteOptions::default();
        write.set_sync(true);

        lease.failed.store(false, Ordering::Release);
        Ok(Self {
            path,
            db,
            cloud: Some(lease),
            family_options: rows,
            families: Mutex::new(names),
            write,
            local: None,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
    }
    pub fn reopen_s3(
        root: &Path,
        name: &str,
        base: &Simulator,
        metadata: &str,
    ) -> Result<Self, BlobError> {
        Self::open_cloud(root, name, base, metadata, false)
    }
    /// Copy a closed, verified local generation. Never publish this directory
    /// until a cold read has compared every row, including the metadata family.
    pub fn import_s3(
        root: &Path,
        source: &Path,
        base: &Simulator,
        metadata: &str,
    ) -> Result<(String, Self), BlobError> {
        let source = Self::inspect_rows(source, metadata, BlockLayout::Default)?;
        source.copy_to_s3(root, base, metadata)
    }

    pub fn copy_to_s3(
        &self,
        root: &Path,
        base: &Simulator,
        metadata: &str,
    ) -> Result<(String, Self), BlobError> {
        let mut random = [0; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut random))
            .map_err(io)?;
        let name = format!("s3-{:032x}", u128::from_be_bytes(random));
        let families = self.families.lock().unwrap().clone();
        {
            let cloud = Self::open_cloud(root, &name, base, metadata, true)?;
            cut("cloud-open");
            for family in &families {
                if family == metadata {
                    cloud.ensure_metadata(metadata, BlockLayout::Default)?;
                } else {
                    cloud.ensure_family(family)?;
                }
                let target = cloud.family(family)?;
                let mut batch = WriteBatch::default();
                for row in self.entries(family, metadata)? {
                    let Entry { key, time, value } = row?;
                    match time {
                        Some(ts) => batch.put_cf_with_ts(&target, key, ts, value),
                        None => batch.put_cf(&target, key, value),
                    }
                    if batch.size_in_bytes() >= 4 * 1024 * 1024 {
                        cloud
                            .db
                            .write_opt(std::mem::take(&mut batch), &cloud.write)
                            .map_err(error)?;
                    }
                }
                if !batch.is_empty() {
                    cloud.db.write_opt(batch, &cloud.write).map_err(error)?;
                }
            }
            cut("cloud-copy");
            cloud.flush()?;
            cut("cloud-flush");
        }
        cut("cloud-close");
        let cloud = Self::reopen_s3(root, &name, base, metadata)?;
        cut("cloud-reopen");
        let found = cloud.families.lock().unwrap().clone();
        for family in compare_families(families, found)? {
            compare_rows(
                self.entries(&family, metadata)?,
                cloud.entries(&family, metadata)?,
            )?;
        }
        sync(&cloud.path)?;
        cut("cloud-generation");
        sync(root)?;
        cut("cloud-parent");
        Ok((name, cloud))
    }
}

fn compare_families(
    mut expected: Vec<String>,
    mut found: Vec<String>,
) -> Result<Vec<String>, BlobError> {
    found.sort();
    expected.sort();
    if found != expected {
        return Err(BlobError::corruption("import family mismatch".into()));
    }
    Ok(expected)
}

fn compare_rows(
    source: impl IntoIterator<Item = Result<Entry, BlobError>>,
    copy: impl IntoIterator<Item = Result<Entry, BlobError>>,
) -> Result<(), BlobError> {
    let mut rows = copy.into_iter();
    for row in source {
        if rows.next().transpose()? != Some(row?) {
            return Err(BlobError::corruption(
                "import row or timestamp mismatch".into(),
            ));
        }
    }
    if rows.next().transpose()?.is_some() {
        return Err(BlobError::corruption("import has trailing row".into()));
    }
    Ok(())
}

#[test]
fn cold_copy_distinguishes_bad_contents_and_failed_reads() {
    let row = |t| {
        Ok(Entry {
            key: vec![0, 1],
            time: Some([t; 16]),
            value: vec![4].into(),
        })
    };
    let failed = || Err(BlobError::storage("iterator read".into()));
    for error in [
        compare_rows([row(1)], vec![failed()]),
        compare_rows([], vec![failed()]),
        compare_rows([failed()], vec![row(1)]),
    ] {
        let error = error.unwrap_err();
        assert!(
            !error.is_corruption() && error.0 == "iterator read",
            "{error}"
        );
    }
    compare_rows([row(1)], vec![row(1)]).unwrap();
    compare_families(vec!["a".into(), "b".into()], vec!["b".into(), "a".into()]).unwrap();
    for error in [
        compare_rows([row(1)], vec![]),
        compare_rows([], vec![row(1)]),
        compare_rows([row(1)], vec![row(2)]),
        compare_families(vec!["a".into()], vec!["b".into()]).map(drop),
    ] {
        let error = error.unwrap_err();
        assert!(error.is_corruption(), "{error}");
    }
}
