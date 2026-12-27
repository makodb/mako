//! Loopback-only S3 placement. The stock Rust binding owns the environment,
//! DB and all CF handles. No endpoint or credentials come from the environment.
#![cfg(feature = "s3-sim")]
#![deny(unsafe_op_in_unsafe_fn)]

use librocksdb_sys::{rocksdb_env_t, rocksdb_t};
use rocksdb::{AsRawPtr, Env, Options, DB};
use std::ffi::{c_char, CStr, CString};
use std::path::Path;

unsafe extern "C" {
    fn mako_s3_prepare(
        dir: *const c_char,
        bucket: *const c_char,
        prefix: *const c_char,
        port: u16,
        fresh: bool,
        journal: bool,
        result: *mut *mut rocksdb_env_t,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn mako_s3_probe_journal(
        bucket: *const c_char,
        prefix: *const c_char,
        port: u16,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn mako_s3_publish(
        db: *mut rocksdb_t,
        dir: *const c_char,
        error: *mut c_char,
        size: usize,
    ) -> bool;
    fn mako_s3_checkpoint(
        db: *mut rocksdb_t,
        dest: *const c_char,
        error: *mut c_char,
        size: usize,
    ) -> bool;
}

fn checked(f: impl FnOnce(*mut c_char, usize) -> bool) -> Result<(), String> {
    let mut error = [0u8; 2048];
    if f(error.as_mut_ptr().cast(), error.len()) {
        Ok(())
    } else {
        let message = CStr::from_bytes_until_nul(&error)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "truncated cloud error".into());
        Err(message)
    }
}

fn cpath(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "NUL in database path".into())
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
    ) -> Result<(), String> {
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
                &mut raw,
                err,
                n,
            )
        })?;
        if raw.is_null() {
            return Err("missing cloud environment".into());
        }
        // SAFETY: single ownership transfer, Options::set_env retains a clone for DB.
        let env = unsafe { Env::from_raw(raw) };
        options.set_env(&env);
        Ok(())
    }

    /// Check bucket access, immutable upload and a conditional read before
    /// enrolling a local journal. Leaves one unreferenced test object.
    pub fn probe_journal(&self) -> Result<(), String> {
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
    pub fn open_journal(
        &self,
        path: &Path,
        mut options: Options,
        fresh: bool,
    ) -> Result<DB, String> {
        let dir = cpath(path)?;
        if !fresh && (!path.join("CURRENT").is_file() || !path.join("IDENTITY").is_file()) {
            return Err("missing local journal metadata".into());
        }
        self.configure(&dir, &mut options, fresh, true)?;
        options.create_if_missing(fresh);
        options.set_error_if_exists(fresh);
        DB::open(&options, path).map_err(|e| e.to_string())
    }

    /// Only open private, generation-scoped paths with the owner lock held.
    pub fn open(&self, path: &Path, options: Options, fresh: bool) -> Result<DB, String> {
        self.open_with_families(path, options, fresh)
            .map(|(db, _)| db)
    }

    pub fn open_with_families(
        &self,
        path: &Path,
        mut options: Options,
        fresh: bool,
    ) -> Result<(DB, Vec<String>), String> {
        let dir = cpath(path)?;
        if fresh && path.try_exists().map_err(|e| e.to_string())? {
            return Err("new cloud generation requires a fresh directory".into());
        }
        self.configure(&dir, &mut options, fresh, false)?;
        options.set_max_manifest_file_size(4 * 1024 * 1024);
        options.set_atomic_flush(true);
        options.create_if_missing(fresh);
        options.set_error_if_exists(fresh);
        let names = if fresh {
            vec!["default".to_string()]
        } else {
            DB::list_cf(&options, path).map_err(|e| e.to_string())?
        };
        if !names.iter().any(|s| s == "default") {
            return Err("missing default family".into());
        }
        let db = DB::open_cf(&options, path, &names).map_err(|e| e.to_string())?;
        if fresh {
            // SAFETY: these are borrows. No callback stores these handles.
            checked(|err, n| unsafe { mako_s3_publish(db.as_raw_ptr(), dir.as_ptr(), err, n) })?;
        }
        Ok((db, names))
    }
}

/// The application owns its consistency barrier. The DB borrow covers the copy.
pub fn checkpoint(db: &DB, path: &Path) -> Result<(), String> {
    let dest = cpath(path)?;
    // SAFETY: the native call borrows the DB and destination until it returns.
    checked(|err, n| unsafe { mako_s3_checkpoint(db.as_raw_ptr(), dest.as_ptr(), err, n) })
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
