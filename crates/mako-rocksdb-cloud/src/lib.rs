//! Loopback-only S3 placement. The stock Rust binding owns the environment,
//! DB and all CF handles. No endpoint or credentials come from the environment.
#![cfg(feature = "s3-sim")]
#![deny(unsafe_op_in_unsafe_fn)]

use librocksdb_sys::{rocksdb_env_t, rocksdb_t};
use rocksdb::{AsRawPtr, Env, Options, DB};
use std::ffi::{c_char, c_int, CStr, CString};
use std::io;
use std::path::Path;

unsafe extern "C" {
    fn mako_s3_prepare(
        dir: *const c_char,
        bucket: *const c_char,
        prefix: *const c_char,
        port: u16,
        fresh: bool,
        journal: bool,
        read_only: bool,
        result: *mut *mut rocksdb_env_t,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn mako_s3_probe_journal(
        bucket: *const c_char,
        prefix: *const c_char,
        port: u16,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn mako_s3_publish(
        db: *mut rocksdb_t,
        dir: *const c_char,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn mako_s3_checkpoint(
        db: *mut rocksdb_t,
        dest: *const c_char,
        metadata: *const c_char,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
}

fn checked(f: impl FnOnce(*mut c_char, usize) -> c_int) -> io::Result<()> {
    let mut error = [0u8; 2048];
    // CloudStatus in native/bridge.cc. An unknown native failure is retryable.
    let kind = match f(error.as_mut_ptr().cast(), error.len()) {
        0 => return Ok(()),
        2 => io::ErrorKind::InvalidData,
        3 => io::ErrorKind::WouldBlock,
        _ => io::ErrorKind::Other,
    };
    let message = CStr::from_bytes_until_nul(&error)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "truncated cloud error".into());
    Err(io::Error::new(kind, message))
}

fn native(error: rocksdb::Error) -> io::Error {
    match error.kind() {
        rocksdb::ErrorKind::Corruption | rocksdb::ErrorKind::ColumnFamilyDropped => {
            io::Error::new(io::ErrorKind::InvalidData, error)
        }
        rocksdb::ErrorKind::Busy => io::Error::new(io::ErrorKind::WouldBlock, error),
        _ => io::Error::other(error),
    }
}

fn cpath(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Simulator {
    port: u16,
    bucket: String,
    prefix: String,
}

impl Simulator {
    /// The test runner provisions the bucket. Prefixes identify a single writer.
    pub fn new(port: u16, bucket: &str, prefix: &str) -> Result<Self, String> {
        if port == 0
            || !(3..=63).contains(&bucket.len())
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || prefix.len() > 800
            || prefix.split('/').any(|s| {
                s.is_empty()
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
        {
            return Err("invalid simulator port, bucket or prefix".into());
        }
        Ok(Self {
            port,
            bucket: bucket.into(),
            prefix: prefix.into(),
        })
    }

    pub fn child(&self, name: &str) -> Result<Self, String> {
        Self::new(
            self.port,
            &self.bucket,
            &format!("{}/{}", self.prefix, name),
        )
    }

    pub fn identity(&self) -> String {
        format!(
            "http://127.0.0.1:{}/{}/{}",
            self.port, self.bucket, self.prefix
        )
    }

    fn configure(
        &self,
        dir: &CStr,
        options: &mut Options,
        fresh: bool,
        journal: bool,
        read_only: bool,
    ) -> io::Result<()> {
        let bucket = CString::new(self.bucket.as_str()).unwrap();
        let prefix = CString::new(self.prefix.as_str()).unwrap();
        let mut raw = std::ptr::null_mut();
        // SAFETY: all strings and out parameters are alive through this synchronous
        // call. The native factory transfers a new C Env wrapper only on success.
        checked(|err, n| unsafe {
            mako_s3_prepare(
                dir.as_ptr(),
                bucket.as_ptr(),
                prefix.as_ptr(),
                self.port,
                fresh,
                journal,
                read_only,
                &mut raw,
                err,
                n,
            )
        })?;
        if raw.is_null() {
            return Err(io::Error::other("missing cloud environment"));
        }
        // Direct simulator users can supply their own options. Update them
        // in place so caller-owned callbacks and caches retain their lifetimes.
        // SAFETY: the setter borrows the exclusively held options for this call.
        unsafe { librocksdb_sys::rocksdb_options_set_allow_fallocate(options.as_raw_ptr(), 0) };
        // SAFETY: single ownership transfer, Options::set_env retains a clone for DB.
        let env = unsafe { Env::from_raw(raw) };
        options.set_env(&env);
        Ok(())
    }

    /// Check bucket access, immutable upload and a conditional read before
    /// enrolling a local journal. Leaves one unreferenced test object.
    pub fn probe_journal(&self) -> io::Result<()> {
        let bucket = CString::new(self.bucket.as_str()).unwrap();
        let prefix = CString::new(self.prefix.as_str()).unwrap();
        // SAFETY: the call borrows these strings and error buffer synchronously.
        checked(|err, n| unsafe {
            mako_s3_probe_journal(bucket.as_ptr(), prefix.as_ptr(), self.port, err, n)
        })
    }

    /// Open a default-family journal under the caller's exclusive owner lock.
    /// The caller binds this exact prefix to the local journal before opening.
    /// Its native WAL, MANIFEST and SST references are required on every reopen.
    pub fn open_journal(&self, path: &Path, mut options: Options, fresh: bool) -> io::Result<DB> {
        let dir = cpath(path)?;
        if !fresh {
            self.check_journal(path)?;
        }
        self.configure(&dir, &mut options, fresh, true, false)?;
        options.create_if_missing(fresh);
        options.set_error_if_exists(fresh);
        DB::open(&options, path).map_err(native)
    }

    fn check_journal(&self, path: &Path) -> io::Result<()> {
        for name in ["CURRENT", "IDENTITY"] {
            if !std::fs::metadata(path.join(name))?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid local journal metadata",
                ));
            }
        }
        Ok(())
    }

    /// The journal filesystem resolves SST references in place. Its WAL
    /// and manifests are local and require no cloud manifest refresh.
    pub fn inspect_journal(&self, path: &Path, mut options: Options) -> io::Result<DB> {
        self.check_journal(path)?;
        self.configure(&cpath(path)?, &mut options, false, true, true)?;
        DB::open_for_read_only(&options, path, false).map_err(native)
    }

    /// Use a private directory for the downloaded manifests, never the
    /// writer's directory. No epoch may be rolled by an inspecting reader.
    pub fn inspect(&self, path: &Path, options: Options) -> io::Result<(DB, Vec<String>)> {
        self.inspect_with_options(path, options, |_| Options::default())
    }

    /// Use exactly the application's comparators, including on the default
    /// family. A different comparator cannot inspect the same SSTs.
    pub fn inspect_with_options(
        &self,
        path: &Path,
        mut options: Options,
        family: impl Fn(&str) -> Options,
    ) -> io::Result<(DB, Vec<String>)> {
        self.configure(&cpath(path)?, &mut options, false, false, true)?;
        options.set_atomic_flush(true);
        let names = DB::list_cf(&options, path).map_err(native)?;
        let descriptors = names.iter().map(|name| (name, family(name)));
        let db = DB::open_cf_with_opts_for_read_only(&options, path, descriptors, false)
            .map_err(native)?;
        Ok((db, names))
    }

    /// Only open private, generation-scoped paths with the owner lock held.
    pub fn open(&self, path: &Path, options: Options, fresh: bool) -> io::Result<DB> {
        self.open_with_families(path, options, fresh)
            .map(|(db, _)| db)
    }

    pub fn open_with_families(
        &self,
        path: &Path,
        options: Options,
        fresh: bool,
    ) -> io::Result<(DB, Vec<String>)> {
        self.open_with_options(path, options, fresh, |_| Options::default())
    }

    pub fn open_with_options(
        &self,
        path: &Path,
        mut options: Options,
        fresh: bool,
        family: impl Fn(&str) -> Options,
    ) -> io::Result<(DB, Vec<String>)> {
        let dir = cpath(path)?;
        if fresh && path.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "new cloud generation requires a fresh directory",
            ));
        }
        self.configure(&dir, &mut options, fresh, false, false)?;
        options.set_max_manifest_file_size(4 * 1024 * 1024);
        options.set_atomic_flush(true);
        options.create_if_missing(fresh);
        options.set_error_if_exists(fresh);
        let names = if fresh {
            vec!["default".to_string()]
        } else {
            DB::list_cf(&options, path).map_err(native)?
        };
        if !names.iter().any(|s| s == "default") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "missing default family",
            ));
        }
        let descriptors = names.iter().map(|name| (name, family(name)));
        let db = DB::open_cf_with_opts(&options, path, descriptors).map_err(native)?;
        if fresh {
            // SAFETY: these are borrows. No callback stores these handles.
            checked(|err, n| unsafe { mako_s3_publish(db.as_raw_ptr(), dir.as_ptr(), err, n) })?;
        }
        Ok((db, names))
    }
}

/// The application owns its consistency barrier. The DB borrow covers the copy.
pub fn checkpoint(db: &DB, path: &Path) -> io::Result<()> {
    checkpoint_rows(db, path, "")
}

/// Mako row families share the default family's comparator. Only the
/// designated metadata family uses RocksDB's bytewise ordering.
pub fn checkpoint_rows(db: &DB, path: &Path, metadata: &str) -> io::Result<()> {
    let dest = cpath(path)?;
    let metadata = CString::new(metadata)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid metadata name"))?;
    // SAFETY: the native call borrows the DB and destination until it returns.
    checked(|err, n| unsafe {
        mako_s3_checkpoint(db.as_raw_ptr(), dest.as_ptr(), metadata.as_ptr(), err, n)
    })
}

impl std::str::FromStr for Simulator {
    type Err = String;
    fn from_str(spec: &str) -> Result<Self, Self::Err> {
        let mut parts = spec.splitn(3, '/');
        Self::new(
            parts
                .next()
                .unwrap_or_default()
                .parse()
                .map_err(|_| "invalid simulation port")?,
            parts.next().ok_or("missing simulation bucket")?,
            parts.next().ok_or("missing simulation prefix")?,
        )
    }
}
