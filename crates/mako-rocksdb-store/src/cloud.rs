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
    failed: AtomicBool,
}

impl Lease {
    pub(super) fn fence(&self) {
        self.failed.store(true, Ordering::Release);
    }
    fn acquire(path: &Path, scope: &Simulator, fresh: bool) -> Result<Self, BlobError> {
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
            failed: AtomicBool::new(true),
        })
    }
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

impl RocksBlobs {
    /// The caller owns a private copy of the local control files and WAL.
    /// Manifest refresh must never touch the selected generation on refusal.
    pub fn inspect_s3(path: &Path, scope: &Simulator) -> Result<Self, BlobError> {
        let (db, families) = scope.inspect(path, strict()).map_err(BlobError::from)?;
        Ok(Self::inspection(path, db, families))
    }

    fn open_cloud(
        root: &Path,
        name: &str,
        base: &Simulator,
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
        let lease = Lease::acquire(&path, &scope, fresh)?;
        let (db, names) = scope
            .open_with_families(&path, strict(), fresh)
            .map_err(BlobError::from)?;
        let mut write = WriteOptions::default();
        write.set_sync(true);

        lease.failed.store(false, Ordering::Release);
        Ok(Self {
            path,
            db,
            cloud: Some(lease),
            family_options: Options::default(),
            families: Mutex::new(names),
            write,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
    }
    pub fn reopen_s3(root: &Path, name: &str, base: &Simulator) -> Result<Self, BlobError> {
        Self::open_cloud(root, name, base, false)
    }
    /// Copy a closed, verified local generation. Never publish this directory
    /// until a cold read has compared every row, including the metadata family.
    pub fn import_s3(
        root: &Path,
        source: &Path,
        base: &Simulator,
    ) -> Result<(String, Self), BlobError> {
        let mut random = [0; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut random))
            .map_err(io)?;
        let name = format!("s3-{:032x}", u128::from_be_bytes(random));
        let families = DB::list_cf(&strict(), source).map_err(error)?;
        let local =
            DB::open_cf_for_read_only(&strict(), source, &families, false).map_err(error)?;
        {
            let cloud = Self::open_cloud(root, &name, base, true)?;
            cut("cloud-open");
            for family in &families {
                cloud.ensure_family(family)?;
                let source = local.cf_handle(family).unwrap();
                let target = cloud.db.cf_handle(family).unwrap();
                let mut batch = WriteBatch::default();
                for row in local.iterator_cf(&source, rocksdb::IteratorMode::Start) {
                    let (key, value) = row.map_err(error)?;
                    batch.put_cf(&target, key, value);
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
        let cloud = Self::reopen_s3(root, &name, base)?;
        cut("cloud-reopen");
        let mut found = cloud.families.lock().unwrap().clone();
        found.sort();
        let mut expected = families;
        expected.sort();
        if found != expected {
            return Err(BlobError::storage("import family mismatch".into()));
        }
        for family in expected {
            let a = local.cf_handle(&family).unwrap();
            let b = cloud
                .db
                .cf_handle(&family)
                .ok_or_else(|| BlobError::storage("import family missing".into()))?;
            let mut rows = cloud.db.iterator_cf(&b, rocksdb::IteratorMode::Start);
            for row in local.iterator_cf(&a, rocksdb::IteratorMode::Start) {
                let actual = rows
                    .next()
                    .ok_or_else(|| BlobError::storage("import missing row".into()))?
                    .map_err(error)?;
                if actual != row.map_err(error)? {
                    return Err(BlobError::storage("import row mismatch".into()));
                }
            }
            if rows.next().is_some() {
                return Err(BlobError::storage("import trailing row or error".into()));
            }
        }
        sync(&cloud.path)?;
        cut("cloud-generation");
        sync(root)?;
        cut("cloud-parent");
        Ok((name, cloud))
    }
}
