//! Simulation-only working generations. One random remote namespace per import.
//! A process exit that skipped Drop leaves a durable fence for offline rebuild.
use super::*;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

fn io(e: std::io::Error) -> BlobError {
    BlobError(format!("cloud generation: {e}"))
}
fn sync(dir: &Path) -> Result<(), BlobError> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(io)
}

pub(super) struct Lease {
    _lock: File,
    dirty: PathBuf,
    failed: AtomicBool,
    pub(super) families: std::sync::Mutex<Vec<String>>,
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
            .map_err(io)?;
        file.try_lock()
            .map_err(|e| BlobError(format!("cloud lease: {e}")))?;
        if path.with_extension("retired").try_exists().map_err(io)? {
            return Err(BlobError("cloud generation retired".into()));
        }
        if fresh {
            let mut f = File::create_new(&location).map_err(io)?;
            f.write_all(scope.identity().as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(io)?;
        } else if fs::read_to_string(&location).map_err(io)? != scope.identity()
            || !path.join("CURRENT").is_file()
            || !path.join("IDENTITY").is_file()
        {
            return Err(BlobError(
                "cloud location or generation identity mismatch".into(),
            ));
        }
        File::create_new(&dirty)
            .and_then(|f| f.sync_all())
            .map_err(|e| BlobError(format!("cloud writer not clean, rebuild required: {e}")))?;
        sync(path.parent().unwrap())?;
        Ok(Self {
            _lock: file,
            dirty,
            failed: AtomicBool::new(true),
            families: Default::default(),
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if !self.failed.load(Ordering::Acquire)
            && !std::thread::panicking()
            && fs::remove_file(&self.dirty).is_ok()
        {
            let _ = sync(self.dirty.parent().unwrap());
        }
    }
}

impl Drop for RocksBlobs {
    fn drop(&mut self) {
        if let Some(lease) = &self.cloud {
            if self.flush_cloud(lease).is_err()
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

fn strict() -> Options {
    let mut o = Options::default();
    o.set_use_fsync(true);
    o.set_paranoid_checks(true);
    o.set_track_and_verify_wals_in_manifest(true);
    o.set_wal_recovery_mode(DBRecoveryMode::AbsoluteConsistency);
    o.set_unordered_write(false);
    o
}

impl RocksBlobs {
    /// Re-read a standalone checkpoint without changing its native inventory.
    pub fn inspect_checkpoint(path: &Path) -> Result<Self, BlobError> {
        let families = DB::list_cf(&strict(), path).map_err(error)?;
        let db = DB::open_cf_for_read_only(&strict(), path, &families, false).map_err(error)?;
        Ok(Self {
            path: path.into(),
            db,
            cloud: None,
            write: WriteOptions::default(),
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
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
            return Err(BlobError("invalid cloud generation".into()));
        }
        let scope = base.child(name).map_err(BlobError)?;
        let path = root.join(name);
        let lease = Lease::acquire(&path, &scope, fresh)?;
        let (db, names) = scope
            .open_with_families(&path, strict(), fresh)
            .map_err(BlobError)?;
        let mut write = WriteOptions::default();
        write.set_sync(true);

        *lease.families.lock().unwrap() = names;
        lease.failed.store(false, Ordering::Release);
        Ok(Self {
            path,
            db,
            cloud: Some(lease),
            write,
            #[cfg(feature = "test-hooks")]
            write_batch_observer: None,
        })
    }
    pub fn reopen_s3(root: &Path, name: &str, base: &Simulator) -> Result<Self, BlobError> {
        Self::open_cloud(root, name, base, false)
    }
    pub(super) fn flush_cloud(&self, lease: &Lease) -> Result<(), BlobError> {
        let names = lease
            .families
            .lock()
            .map_err(|_| BlobError("cloud family lock".into()))?;
        let handles = names
            .iter()
            .map(|n| {
                self.db
                    .cf_handle(n)
                    .ok_or_else(|| BlobError("missing cloud family".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut opts = FlushOptions::default();
        opts.set_wait(true);
        self.db
            .flush_cfs_opt(&handles.iter().collect::<Vec<_>>(), &opts)
            .map_err(error)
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
            cloud.flush()?;
        }
        let cloud = Self::reopen_s3(root, &name, base)?;
        let mut found = cloud
            .cloud
            .as_ref()
            .unwrap()
            .families
            .lock()
            .unwrap()
            .clone();
        found.sort();
        let mut expected = families;
        expected.sort();
        if found != expected {
            return Err(BlobError("import family mismatch".into()));
        }
        for family in expected {
            let a = local.cf_handle(&family).unwrap();
            let b = cloud
                .db
                .cf_handle(&family)
                .ok_or_else(|| BlobError("import family missing".into()))?;
            let mut rows = cloud.db.iterator_cf(&b, rocksdb::IteratorMode::Start);
            for row in local.iterator_cf(&a, rocksdb::IteratorMode::Start) {
                let actual = rows
                    .next()
                    .ok_or_else(|| BlobError("import missing row".into()))?
                    .map_err(error)?;
                if actual != row.map_err(error)? {
                    return Err(BlobError("import row mismatch".into()));
                }
            }
            if rows.next().is_some() {
                return Err(BlobError("import trailing row or error".into()));
            }
        }
        sync(&cloud.path)?;
        sync(root)?;
        Ok((name, cloud))
    }
}
