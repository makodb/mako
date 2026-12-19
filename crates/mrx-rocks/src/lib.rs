//! [`Blobs`] over RocksDB, through its stable C API.
//!
//! The C API rather than a Rust crate on purpose. `rust-rocksdb` would
//! vendor and build its own RocksDB, which then coexists with the one
//! mako already links — two copies of the same library in one process,
//! with two sets of global state, is a class of bug worth avoiding
//! outright. `rocksdb/c.h` is the ABI the existing build already
//! provides.
//!
//! # Errors are strings that must be freed
//!
//! Every fallible `rocksdb_*` call takes a `char **errptr`. Non-null
//! means failure and the caller owns the string. Forgetting to free it
//! leaks on exactly the path where things are already going wrong, so
//! every call here goes through the private `Err0` guard, which frees
//! on drop.

use std::ffi::{c_char, c_uchar, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

use mrx_core::{BlobError, BlobOp, Blobs, BoundedEntryVisitor, EntryVisitor};

mod optimistic;
pub use optimistic::{OptimisticCommitError, OptimisticDatabase, OptimisticTransaction};

mod sys {
    #![allow(non_camel_case_types)]
    use std::ffi::{c_char, c_int, c_uchar};

    macro_rules! opaque {
        ($($n:ident),* $(,)?) => {$(
            #[repr(C)]
            pub struct $n {
                _private: [u8; 0],
            }
        )*};
    }
    opaque!(
        rocksdb_t,
        rocksdb_options_t,
        rocksdb_block_based_table_options_t,
        rocksdb_filterpolicy_t,
        rocksdb_readoptions_t,
        rocksdb_writeoptions_t,
        rocksdb_flushoptions_t,
        rocksdb_writebatch_t,
        rocksdb_iterator_t,
        rocksdb_snapshot_t,
        rocksdb_checkpoint_t,
        rocksdb_optimistictransactiondb_t,
        rocksdb_optimistictransaction_options_t,
        rocksdb_transaction_t,
    );

    extern "C" {
        pub fn rocksdb_options_create() -> *mut rocksdb_options_t;
        pub fn rocksdb_options_destroy(o: *mut rocksdb_options_t);
        pub fn rocksdb_get_options_from_string(
            base: *const rocksdb_options_t,
            text: *const c_char,
            result: *mut rocksdb_options_t,
            err: *mut *mut c_char,
        );
        pub fn rocksdb_options_set_create_if_missing(o: *mut rocksdb_options_t, v: c_uchar);
        pub fn rocksdb_options_set_wal_recovery_mode(o: *mut rocksdb_options_t, v: c_int);
        pub fn rocksdb_options_set_unordered_write(o: *mut rocksdb_options_t, v: c_uchar);
        pub fn rocksdb_block_based_options_create() -> *mut rocksdb_block_based_table_options_t;
        pub fn rocksdb_block_based_options_destroy(o: *mut rocksdb_block_based_table_options_t);
        pub fn rocksdb_block_based_options_set_block_size(
            o: *mut rocksdb_block_based_table_options_t,
            value: usize,
        );
        pub fn rocksdb_block_based_options_set_block_size_deviation(
            o: *mut rocksdb_block_based_table_options_t,
            value: c_int,
        );
        pub fn rocksdb_block_based_options_set_index_type(
            o: *mut rocksdb_block_based_table_options_t,
            value: c_int,
        );
        pub fn rocksdb_filterpolicy_create_bloom_full(bits: f64) -> *mut rocksdb_filterpolicy_t;
        pub fn rocksdb_block_based_options_set_filter_policy(
            o: *mut rocksdb_block_based_table_options_t,
            filter: *mut rocksdb_filterpolicy_t,
        );
        pub fn rocksdb_options_set_block_based_table_factory(
            o: *mut rocksdb_options_t,
            table: *mut rocksdb_block_based_table_options_t,
        );

        pub fn rocksdb_readoptions_create() -> *mut rocksdb_readoptions_t;
        pub fn rocksdb_readoptions_destroy(o: *mut rocksdb_readoptions_t);
        pub fn rocksdb_readoptions_set_snapshot(
            o: *mut rocksdb_readoptions_t,
            snapshot: *const rocksdb_snapshot_t,
        );
        pub fn rocksdb_readoptions_set_iterate_lower_bound(
            o: *mut rocksdb_readoptions_t,
            key: *const c_char,
            len: usize,
        );
        pub fn rocksdb_readoptions_set_iterate_upper_bound(
            o: *mut rocksdb_readoptions_t,
            key: *const c_char,
            len: usize,
        );
        pub fn rocksdb_create_snapshot(db: *mut rocksdb_t) -> *const rocksdb_snapshot_t;
        pub fn rocksdb_release_snapshot(db: *mut rocksdb_t, snapshot: *const rocksdb_snapshot_t);
        pub fn rocksdb_checkpoint_object_create(
            db: *mut rocksdb_t,
            err: *mut *mut c_char,
        ) -> *mut rocksdb_checkpoint_t;
        pub fn rocksdb_checkpoint_object_destroy(checkpoint: *mut rocksdb_checkpoint_t);
        pub fn rocksdb_checkpoint_create(
            checkpoint: *mut rocksdb_checkpoint_t,
            path: *const c_char,
            log_size_for_flush: u64,
            err: *mut *mut c_char,
        );

        pub fn rocksdb_writeoptions_create() -> *mut rocksdb_writeoptions_t;
        pub fn rocksdb_writeoptions_destroy(o: *mut rocksdb_writeoptions_t);
        pub fn rocksdb_writeoptions_set_sync(o: *mut rocksdb_writeoptions_t, v: c_uchar);
        pub fn rocksdb_writeoptions_disable_WAL(o: *mut rocksdb_writeoptions_t, v: c_int);

        pub fn rocksdb_flushoptions_create() -> *mut rocksdb_flushoptions_t;
        pub fn rocksdb_flushoptions_destroy(o: *mut rocksdb_flushoptions_t);
        pub fn rocksdb_flushoptions_set_wait(o: *mut rocksdb_flushoptions_t, v: c_uchar);

        pub fn rocksdb_open(
            o: *const rocksdb_options_t,
            name: *const c_char,
            err: *mut *mut c_char,
        ) -> *mut rocksdb_t;
        pub fn rocksdb_close(db: *mut rocksdb_t);
        pub fn rocksdb_disable_file_deletions(db: *mut rocksdb_t, err: *mut *mut c_char);
        pub fn rocksdb_enable_file_deletions(
            db: *mut rocksdb_t,
            force: c_uchar,
            err: *mut *mut c_char,
        );
        pub fn rocksdb_flush(
            db: *mut rocksdb_t,
            o: *const rocksdb_flushoptions_t,
            err: *mut *mut c_char,
        );
        pub fn rocksdb_compact_range(
            db: *mut rocksdb_t,
            start_key: *const c_char,
            start_key_len: usize,
            limit_key: *const c_char,
            limit_key_len: usize,
        );
        pub fn rocksdb_approximate_sizes(
            db: *mut rocksdb_t,
            count: c_int,
            starts: *const *const c_char,
            start_lengths: *const usize,
            limits: *const *const c_char,
            limit_lengths: *const usize,
            sizes: *mut u64,
            err: *mut *mut c_char,
        );

        pub fn rocksdb_get(
            db: *mut rocksdb_t,
            o: *const rocksdb_readoptions_t,
            key: *const c_char,
            keylen: usize,
            vallen: *mut usize,
            err: *mut *mut c_char,
        ) -> *mut c_char;

        pub fn rocksdb_write(
            db: *mut rocksdb_t,
            o: *const rocksdb_writeoptions_t,
            batch: *mut rocksdb_writebatch_t,
            err: *mut *mut c_char,
        );

        pub fn rocksdb_writebatch_create() -> *mut rocksdb_writebatch_t;
        pub fn rocksdb_writebatch_destroy(b: *mut rocksdb_writebatch_t);
        pub fn rocksdb_writebatch_put(
            b: *mut rocksdb_writebatch_t,
            key: *const c_char,
            klen: usize,
            val: *const c_char,
            vlen: usize,
        );
        pub fn rocksdb_writebatch_delete(
            b: *mut rocksdb_writebatch_t,
            key: *const c_char,
            klen: usize,
        );

        pub fn rocksdb_create_iterator(
            db: *mut rocksdb_t,
            o: *const rocksdb_readoptions_t,
        ) -> *mut rocksdb_iterator_t;
        pub fn rocksdb_iter_destroy(it: *mut rocksdb_iterator_t);
        pub fn rocksdb_iter_seek(it: *mut rocksdb_iterator_t, key: *const c_char, klen: usize);
        pub fn rocksdb_iter_valid(it: *const rocksdb_iterator_t) -> c_uchar;
        pub fn rocksdb_iter_next(it: *mut rocksdb_iterator_t);
        pub fn rocksdb_iter_prev(it: *mut rocksdb_iterator_t);
        pub fn rocksdb_iter_seek_to_last(it: *mut rocksdb_iterator_t);
        pub fn rocksdb_iter_key(it: *const rocksdb_iterator_t, klen: *mut usize) -> *const c_char;
        pub fn rocksdb_iter_value(it: *const rocksdb_iterator_t, vlen: *mut usize)
            -> *const c_char;
        pub fn rocksdb_iter_get_error(it: *const rocksdb_iterator_t, err: *mut *mut c_char);

        pub fn rocksdb_optimistictransactiondb_open(
            o: *const rocksdb_options_t,
            name: *const c_char,
            err: *mut *mut c_char,
        ) -> *mut rocksdb_optimistictransactiondb_t;
        pub fn rocksdb_optimistictransactiondb_close(db: *mut rocksdb_optimistictransactiondb_t);
        pub fn rocksdb_optimistictransaction_options_create(
        ) -> *mut rocksdb_optimistictransaction_options_t;
        pub fn rocksdb_optimistictransaction_options_destroy(
            o: *mut rocksdb_optimistictransaction_options_t,
        );
        pub fn rocksdb_optimistictransaction_options_set_set_snapshot(
            o: *mut rocksdb_optimistictransaction_options_t,
            v: c_uchar,
        );
        pub fn rocksdb_optimistictransaction_begin(
            db: *mut rocksdb_optimistictransactiondb_t,
            write: *const rocksdb_writeoptions_t,
            options: *const rocksdb_optimistictransaction_options_t,
            old: *mut rocksdb_transaction_t,
        ) -> *mut rocksdb_transaction_t;
        pub fn rocksdb_transaction_destroy(tx: *mut rocksdb_transaction_t);
        // The wrapper is allocated by the C API and freed with rocksdb_free;
        // its underlying snapshot belongs to the transaction.
        pub fn rocksdb_transaction_get_snapshot(
            tx: *mut rocksdb_transaction_t,
        ) -> *const rocksdb_snapshot_t;
        pub fn rocksdb_transaction_get_for_update(
            tx: *mut rocksdb_transaction_t,
            read: *const rocksdb_readoptions_t,
            key: *const c_char,
            klen: usize,
            vlen: *mut usize,
            exclusive: c_uchar,
            err: *mut *mut c_char,
        ) -> *mut c_char;
        pub fn rocksdb_transaction_put(
            tx: *mut rocksdb_transaction_t,
            key: *const c_char,
            klen: usize,
            value: *const c_char,
            vlen: usize,
            err: *mut *mut c_char,
        );
        pub fn rocksdb_transaction_delete(
            tx: *mut rocksdb_transaction_t,
            key: *const c_char,
            klen: usize,
            err: *mut *mut c_char,
        );
        pub fn rocksdb_transaction_create_iterator(
            tx: *mut rocksdb_transaction_t,
            read: *const rocksdb_readoptions_t,
        ) -> *mut rocksdb_iterator_t;
        pub fn rocksdb_transaction_commit(tx: *mut rocksdb_transaction_t, err: *mut *mut c_char);
        pub fn rocksdb_transaction_rollback(tx: *mut rocksdb_transaction_t, err: *mut *mut c_char);

        pub fn rocksdb_free(p: *mut std::ffi::c_void);
    }
}

/// An owned RocksDB error string.
///
/// Exists so the free cannot be forgotten on the error path.
struct Err0(*mut c_char);

impl Err0 {
    fn new() -> Self {
        Self(ptr::null_mut())
    }

    fn as_mut(&mut self) -> *mut *mut c_char {
        &mut self.0
    }

    /// Convert a non-null error into `Err`, freeing the string.
    fn check(&mut self, what: &str) -> Result<(), BlobError> {
        if self.0.is_null() {
            return Ok(());
        }
        // SAFETY: RocksDB guarantees a NUL-terminated string here.
        let msg = unsafe { CStr::from_ptr(self.0) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: the string was allocated by RocksDB's allocator.
        unsafe { sys::rocksdb_free(self.0.cast()) };
        self.0 = ptr::null_mut();
        Err(BlobError(format!("{what}: {msg}")))
    }
}

impl Drop for Err0 {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: as above.
            unsafe { sys::rocksdb_free(self.0.cast()) };
        }
    }
}

/// Keeps iterator-owned key/value buffers and native resources scoped to the
/// database borrow, including callback errors and unwinding panics.
struct Entries<'a> {
    raw: *mut sys::rocksdb_iterator_t,
    _database: &'a RocksBlobs,
}

impl Drop for Entries<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard owns the iterator, never transferred elsewhere.
        unsafe { sys::rocksdb_iter_destroy(self.raw) };
    }
}

struct ReadOptions(*mut sys::rocksdb_readoptions_t);

impl Drop for ReadOptions {
    fn drop(&mut self) {
        // SAFETY: this guard owns one options handle, after its iterator drops.
        unsafe { sys::rocksdb_readoptions_destroy(self.0) };
    }
}

/// How durable each writeback batch should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// Request an `fsync` for every batch.
    Sync,
    /// WAL enabled with `sync=false`; disk persistence is asynchronous.
    Wal,
    /// No WAL. Fastest and the weakest: only correct where the durable
    /// store is itself a cache of something else.
    None,
}

/// SST block packing and filters. Cache, write-buffer and compaction budgets
/// stay unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlockLayout {
    #[default]
    Default,
    /// Use 1 KiB target blocks, early boundaries, full first/last-key indexes and
    /// ten-bit whole-key Bloom filters to limit large-value decompression during
    /// small metadata reads and forward range scans.
    LargeValues,
}

// Shared defaults for the raw backend and native optimistic baseline.
fn database_options(strict: bool, create: bool) -> Result<*mut sys::rocksdb_options_t, BlobError> {
    database_options_with_layout(strict, create, BlockLayout::Default)
}

fn database_options_with_layout(
    strict: bool,
    create: bool,
    layout: BlockLayout,
) -> Result<*mut sys::rocksdb_options_t, BlobError> {
    // SAFETY: constructor and setters operate on a newly owned options handle.
    unsafe {
        let opts = sys::rocksdb_options_create();
        sys::rocksdb_options_set_create_if_missing(opts, u8::from(create));
        // WALRecoveryMode: absolute consistency = 1, point-in-time = 2.
        sys::rocksdb_options_set_wal_recovery_mode(opts, if strict { 1 } else { 2 });
        sys::rocksdb_options_set_unordered_write(opts, 0);
        if layout == BlockLayout::LargeValues {
            let table = sys::rocksdb_block_based_options_create();
            // Keep the early-flush threshold below even a single empty entry.
            // A 4 KiB target leaves a 41-byte threshold and can still pack tiny
            // metadata with the following large value. 100 disables the check.
            sys::rocksdb_block_based_options_set_block_size(table, 1024);
            sys::rocksdb_block_based_options_set_block_size_deviation(table, 99);
            // IndexType::kBinarySearchWithFirstKey = 3. Range seeks can inspect
            // the first key without decompressing an unrelated large block.
            sys::rocksdb_block_based_options_set_index_type(table, 3);
            // A missing metadata key could otherwise read the next large
            // block even after splitting. The setter takes ownership of the
            // filter; the table factory retains shared ownership of it.
            let filter = sys::rocksdb_filterpolicy_create_bloom_full(10.0);
            sys::rocksdb_block_based_options_set_filter_policy(table, filter);
            sys::rocksdb_options_set_block_based_table_factory(opts, table);
            sys::rocksdb_block_based_options_destroy(table);
            // Shortened separator keys can select the preceding large block
            // when seeking into a gap. Keep its actual last key in the index.
            // This option has no dedicated C setter; the parser preserves the
            // other table settings from opts and reports unsupported versions.
            let configured = sys::rocksdb_options_create();
            let mut error = Err0::new();
            sys::rocksdb_get_options_from_string(
                opts,
                c"block_based_table_factory={index_shortening=kNoShortening;}".as_ptr(),
                configured,
                error.as_mut(),
            );
            sys::rocksdb_options_destroy(opts);
            if let Err(failure) = error.check("configure large-value index") {
                sys::rocksdb_options_destroy(configured);
                return Err(failure);
            }
            return Ok(configured);
        }
        Ok(opts)
    }
}

fn write_options(durability: Durability) -> *mut sys::rocksdb_writeoptions_t {
    // SAFETY: constructor and setters operate on a newly owned options handle.
    unsafe {
        let write = sys::rocksdb_writeoptions_create();
        match durability {
            Durability::Sync => sys::rocksdb_writeoptions_set_sync(write, 1),
            Durability::Wal => sys::rocksdb_writeoptions_set_sync(write, 0),
            Durability::None => sys::rocksdb_writeoptions_disable_WAL(write, 1),
        }
        write
    }
}

/// A synchronous observation point around one RocksDB batch write.
///
/// Available only with the `test-hooks` feature. These points bracket the
/// opaque `rocksdb_write` C call; they do not run inside RocksDB's WAL append,
/// sync, or memtable installation. The linked C API exposes no such internal
/// callback seam.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteBatchHookPoint {
    /// Every operation has been copied into the native `WriteBatch`.
    BatchConstructed,
    /// Immediately before entering `rocksdb_write`.
    BeforeWrite,
    /// Immediately after `rocksdb_write` returns, before error handling.
    AfterWrite,
}

/// A RocksDB database, usable as the cache's system of record.
pub struct RocksBlobs {
    path: PathBuf,
    db: *mut sys::rocksdb_t,
    opts: *mut sys::rocksdb_options_t,
    read: *mut sys::rocksdb_readoptions_t,
    write: *mut sys::rocksdb_writeoptions_t,
    #[cfg(feature = "test-hooks")]
    write_batch_observer:
        Option<std::sync::Arc<dyn Fn(WriteBatchHookPoint) + Send + Sync + 'static>>,
}

// SAFETY: RocksDB's `rocksdb_t` is documented as safe for concurrent use
// from multiple threads, which is the entire basis of its API. The option
// objects are read-only after construction here — nothing mutates them
// after `open` returns.
unsafe impl Send for RocksBlobs {}
// SAFETY: as above.
unsafe impl Sync for RocksBlobs {}

/// Retain obsolete files during an external filesystem snapshot. A shared
/// reference keeps the exact RocksDB generation alive until release.
pub struct FileRetention(Option<Arc<RocksBlobs>>);

impl FileRetention {
    /// Balance just this guard's disable call, even with overlapping backups.
    pub fn release(&mut self) -> Result<(), BlobError> {
        if let Some(owner) = &self.0 {
            let mut e = Err0::new();
            // SAFETY: owner holds the native handle throughout the call.
            unsafe { sys::rocksdb_enable_file_deletions(owner.db, 0, e.as_mut()) };
            e.check("rocksdb_enable_file_deletions")?;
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

impl RocksBlobs {
    /// Open (creating if needed) at `path` with ordered writes and point-in-time
    /// WAL recovery. Corruption stops WAL recovery at a consistent point rather
    /// than skipping arbitrary records that may contain checkpoint prerequisites.
    pub fn open(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, false, true, BlockLayout::Default)
    }

    /// Open with absolute-consistency WAL recovery. A damaged WAL is an error,
    /// never permission to silently truncate a durable application prefix.
    pub fn open_strict(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_strict_with_layout(path, durability, BlockLayout::Default)
    }

    /// Reopen a durable authority without creating a replacement if it is lost.
    pub fn open_existing_strict(path: &Path, durability: Durability) -> Result<Self, BlobError> {
        Self::open_existing_strict_with_layout(path, durability, BlockLayout::Default)
    }

    /// Strict recovery with an explicit block-packing policy for new SSTs.
    pub fn open_strict_with_layout(
        path: &Path,
        durability: Durability,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, true, true, layout)
    }

    /// Reopen without replacing missing storage, retaining the selected layout.
    pub fn open_existing_strict_with_layout(
        path: &Path,
        durability: Durability,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        Self::open_with_recovery(path, durability, true, false, layout)
    }

    fn open_with_recovery(
        path: &Path,
        durability: Durability,
        strict: bool,
        create: bool,
        layout: BlockLayout,
    ) -> Result<Self, BlobError> {
        // Keep file observations tied to the opened directory if the process
        // later changes its working directory. RocksDB stores WAL and SST files
        // in this directory with the adapter's fixed options.
        let path = std::path::absolute(path)
            .map_err(|error| BlobError(format!("database absolute path: {error}")))?;
        let cpath = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| BlobError("database path contains a NUL byte".into()))?;

        // SAFETY: native constructors have no preconditions. Each handle is
        // destroyed exactly once, in Drop or on an early-return path. The
        // options parser releases its temporary handles before returning errors.
        unsafe {
            let opts = database_options_with_layout(strict, create, layout)?;

            // DELIBERATELY NOT `increase_parallelism` OR
            // `optimize_level_style_compaction`.
            //
            // Both look like free wins and neither is, here. RocksDB sits
            // BEHIND a cache: it takes coalesced batches from one flusher
            // thread, not the application's write rate, so the thing to
            // optimise is how little CPU it steals from the foreground —
            // not how fast it can ingest.
            //
            // `increase_parallelism(available_parallelism())` spawned 64
            // background threads on this machine, to compete with the
            // application's writers for the same cores, and
            // `optimize_level_style_compaction(512 MiB)` bought more
            // compaction work on top. Measured against the C++ cache,
            // which sets neither, this made the Rust arm look far slower
            // than it is — the benchmark was comparing two different
            // RocksDB configurations and calling the difference a
            // language gap.
            //
            // Callers who genuinely want a heavier RocksDB should say so
            // explicitly rather than inherit it from a default.

            let write = write_options(durability);

            let mut e = Err0::new();
            let db = sys::rocksdb_open(opts, cpath.as_ptr(), e.as_mut());
            if let Err(err) = e.check("rocksdb_open") {
                sys::rocksdb_writeoptions_destroy(write);
                sys::rocksdb_options_destroy(opts);
                return Err(err);
            }
            if db.is_null() {
                sys::rocksdb_writeoptions_destroy(write);
                sys::rocksdb_options_destroy(opts);
                return Err(BlobError("rocksdb_open returned null".into()));
            }

            Ok(Self {
                path,
                db,
                opts,
                read: sys::rocksdb_readoptions_create(),
                write,
                #[cfg(feature = "test-hooks")]
                write_batch_observer: None,
            })
        }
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

    /// Retain files until the returned guard is released. The database may
    /// still compact and append metadata, so use an atomic filesystem snapshot.
    pub fn retain_files(self: &Arc<Self>) -> Result<FileRetention, BlobError> {
        let mut e = Err0::new();
        // SAFETY: self owns the native handle and Err0 receives any error.
        unsafe { sys::rocksdb_disable_file_deletions(self.db, e.as_mut()) };
        e.check("rocksdb_disable_file_deletions")?;
        Ok(FileRetention(Some(Arc::clone(self))))
    }

    /// Flush active memtables synchronously for a backup or shutdown.
    pub fn flush(&self) -> Result<(), BlobError> {
        // RocksDB's flush entry point takes a dedicated flush-options
        // handle, not the database options used at open. Waiting makes this
        // method's completion contract literal: the memtable flush has
        // completed before it returns.
        // SAFETY: created here and destroyed exactly once below.
        let flush = unsafe { sys::rocksdb_flushoptions_create() };
        // SAFETY: `flush` is live for both calls and `db` remains live for
        // the duration of `self`.
        unsafe { sys::rocksdb_flushoptions_set_wait(flush, 1) };
        let mut e = Err0::new();
        // SAFETY: `db` and `flush` are live for this call.
        unsafe { sys::rocksdb_flush(self.db, flush, e.as_mut()) };
        // SAFETY: the call above has returned and this is the unique handle.
        unsafe { sys::rocksdb_flushoptions_destroy(flush) };
        e.check("rocksdb_flush")
    }

    /// Estimated SST bytes in `[start, end)`, accounting for native compression
    /// and block layout. Shared WAL files and unflushed memtables are excluded.
    /// This samples current physical files; it is not an MVCC data read.
    pub fn approximate_disk_size(&self, start: &[u8], end: &[u8]) -> Result<u64, BlobError> {
        if start >= end {
            return Ok(0);
        }
        let starts = [start.as_ptr().cast()];
        let limits = [end.as_ptr().cast()];
        let mut size = 0;
        let mut error = Err0::new();
        // SAFETY: the database, both byte slices and all single-element arrays
        // remain live for this synchronous call. RocksDB writes one u64 and
        // returns any owned error allocation through Err0.
        unsafe {
            sys::rocksdb_approximate_sizes(
                self.db,
                1,
                starts.as_ptr(),
                [start.len()].as_ptr(),
                limits.as_ptr(),
                [end.len()].as_ptr(),
                &mut size,
                error.as_mut(),
            );
        }
        error.check("rocksdb_approximate_sizes")?;
        Ok(size)
    }

    /// Lease one native snapshot across any number of point reads and scans.
    pub fn snapshot(self: &Arc<Self>) -> Result<Snapshot, BlobError> {
        // SAFETY: the returned lease owns an Arc retaining the database.
        let raw = unsafe { sys::rocksdb_create_snapshot(self.db) };
        if raw.is_null() {
            return Err(BlobError("rocksdb_create_snapshot returned null".into()));
        }
        // SAFETY: these options are private and immutable after construction.
        let read = unsafe { sys::rocksdb_readoptions_create() };
        unsafe { sys::rocksdb_readoptions_set_snapshot(read, raw) };
        Ok(Snapshot {
            database: Arc::clone(self),
            raw,
            read,
        })
    }

    /// Create a consistent native checkpoint at a nonexistent destination.
    pub fn checkpoint(&self, destination: &Path) -> Result<(), BlobError> {
        let path = CString::new(destination.as_os_str().as_encoded_bytes())
            .map_err(|_| BlobError("checkpoint path contains NUL".into()))?;
        let mut error = Err0::new();
        // SAFETY: the database outlives the temporary checkpoint object.
        let checkpoint = unsafe { sys::rocksdb_checkpoint_object_create(self.db, error.as_mut()) };
        error.check("rocksdb_checkpoint_object_create")?;
        if checkpoint.is_null() {
            return Err(BlobError("rocksdb checkpoint returned null".into()));
        }
        // SAFETY: checkpoint and path remain live; zero requests a WAL flush.
        unsafe {
            sys::rocksdb_checkpoint_create(checkpoint, path.as_ptr(), 0, error.as_mut());
            sys::rocksdb_checkpoint_object_destroy(checkpoint);
        }
        error.check("rocksdb_checkpoint_create")
    }
}

impl Drop for RocksBlobs {
    fn drop(&mut self) {
        // SAFETY: each handle was created once and is destroyed once.
        // Order matters: the DB must close before its options.
        unsafe {
            sys::rocksdb_readoptions_destroy(self.read);
            sys::rocksdb_writeoptions_destroy(self.write);
            sys::rocksdb_close(self.db);
            sys::rocksdb_options_destroy(self.opts);
        }
    }
}

impl Blobs for RocksBlobs {
    /// Sum logical lengths of regular files immediately inside the database
    /// directory, including WAL, SST, MANIFEST and diagnostic files. This does
    /// not measure allocated filesystem blocks or recurse into subdirectories.
    /// Compaction may create or remove files during this observation.
    fn disk_usage_bytes(&self) -> Result<Option<u64>, BlobError> {
        let entries = std::fs::read_dir(&self.path)
            .map_err(|error| BlobError(format!("database disk usage: {error}")))?;
        let mut bytes = 0_u64;
        for entry in entries {
            let entry =
                entry.map_err(|error| BlobError(format!("database disk usage: {error}")))?;
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(BlobError(format!("database disk usage: {error}"))),
            };
            if metadata.is_file() {
                bytes = bytes
                    .checked_add(metadata.len())
                    .ok_or_else(|| BlobError("database disk usage overflow".into()))?;
            }
        }
        Ok(Some(bytes))
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        let mut len: usize = 0;
        let mut e = Err0::new();
        // SAFETY: `key` is a valid slice; RocksDB copies it. The returned
        // pointer is owned by us and freed below.
        let p = unsafe {
            sys::rocksdb_get(
                self.db,
                self.read,
                key.as_ptr() as *const c_char,
                key.len(),
                &mut len,
                e.as_mut(),
            )
        };
        e.check("rocksdb_get")?;
        if p.is_null() {
            return Ok(None);
        }
        // SAFETY: `p` points at `len` initialised bytes allocated by
        // RocksDB, which we copy and then free.
        let v = unsafe { std::slice::from_raw_parts(p as *const u8, len) }.to_vec();
        // SAFETY: allocated by RocksDB's allocator.
        unsafe { sys::rocksdb_free(p.cast()) };
        Ok(Some(v))
    }

    fn write_batch(&self, ops: &[BlobOp<'_>]) -> Result<(), BlobError> {
        if ops.is_empty() {
            return Ok(());
        }
        // SAFETY: created here, destroyed on every path below.
        let batch = unsafe { sys::rocksdb_writebatch_create() };
        // SAFETY: `batch` is live; every slice is valid and is copied by
        // RocksDB before these calls return.
        unsafe {
            for op in ops {
                match op {
                    BlobOp::Put { key, val } => sys::rocksdb_writebatch_put(
                        batch,
                        key.as_ptr() as *const c_char,
                        key.len(),
                        val.as_ptr() as *const c_char,
                        val.len(),
                    ),
                    BlobOp::Delete { key } => sys::rocksdb_writebatch_delete(
                        batch,
                        key.as_ptr() as *const c_char,
                        key.len(),
                    ),
                }
            }
        }
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::BatchConstructed);

        let mut e = Err0::new();
        // SAFETY: as above. A WriteBatch is applied atomically, which is
        // the all-or-nothing guarantee the cache relies on.
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::BeforeWrite);
        unsafe { sys::rocksdb_write(self.db, self.write, batch, e.as_mut()) };
        #[cfg(feature = "test-hooks")]
        self.observe_write_batch(WriteBatchHookPoint::AfterWrite);
        // SAFETY: destroyed exactly once, after the write it describes.
        unsafe { sys::rocksdb_writebatch_destroy(batch) };
        e.check("rocksdb_write")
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
        // SAFETY: both handles remain live through the database borrow.
        let raw = unsafe { sys::rocksdb_create_iterator(self.db, self.read) };
        if raw.is_null() {
            return Err(BlobError("rocksdb_create_iterator returned null".into()));
        }
        let iterator = Entries {
            raw,
            _database: self,
        };
        // SAFETY: the iterator remains live for the block and Drop releases it
        // on normal completion, errors, and callback panics. Buffers belong to
        // the iterator and remain valid until next/seek/destruction. The callback
        // borrows them only for its call; it cannot retain a borrowed reference.
        unsafe {
            sys::rocksdb_iter_seek(iterator.raw, start.as_ptr().cast::<c_char>(), start.len());
            let mut visited = 0;
            while visited < max_entries && sys::rocksdb_iter_valid(iterator.raw) != 0 as c_uchar {
                let mut klen: usize = 0;
                let mut vlen: usize = 0;
                let kp = sys::rocksdb_iter_key(iterator.raw, &mut klen);
                let vp = sys::rocksdb_iter_value(iterator.raw, &mut vlen);
                if (kp.is_null() && klen != 0)
                    || (vp.is_null() && vlen != 0)
                    || klen > isize::MAX as usize
                    || vlen > isize::MAX as usize
                {
                    return Err(BlobError(
                        "rocksdb iterator returned an invalid buffer".into(),
                    ));
                }
                // Empty slices do not require a native pointer. This avoids
                // constructing a Rust slice from a possible null empty buffer.
                let key = if klen == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(kp.cast::<u8>(), klen)
                };
                let value = if vlen == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(vp.cast::<u8>(), vlen)
                };
                visited += 1;
                if !visitor(key, value)? || visited == max_entries {
                    break;
                }
                sys::rocksdb_iter_next(iterator.raw);
            }
            let mut e = Err0::new();
            sys::rocksdb_iter_get_error(iterator.raw, e.as_mut());
            e.check("rocksdb iteration")
        }
    }
}

/// An owned native snapshot; it also retains the database and its generation.
pub struct Snapshot {
    database: Arc<RocksBlobs>,
    raw: *const sys::rocksdb_snapshot_t,
    read: *mut sys::rocksdb_readoptions_t,
}

// SAFETY: RocksDB snapshots are immutable, and the private read options never
// change after construction. The Arc keeps the native DB open.
unsafe impl Send for Snapshot {}
// SAFETY: all operations create independent native iterators.
unsafe impl Sync for Snapshot {}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: both native objects belong to this lease and the DB is live.
        unsafe {
            sys::rocksdb_readoptions_destroy(self.read);
            sys::rocksdb_release_snapshot(self.database.db, self.raw);
        }
    }
}

impl Snapshot {
    /// Request synchronous manual compaction on the leased physical
    /// generation. The C API returns no status or reclamation guarantee.
    /// No logical values or snapshot visibility are changed.
    pub fn compact_range(&self, start: &[u8], end: &[u8]) {
        if start >= end {
            return;
        }
        // SAFETY: this snapshot retains the database handle. Both borrowed
        // non-null buffers and their lengths are valid through the call.
        unsafe {
            sys::rocksdb_compact_range(
                self.database.db,
                start.as_ptr().cast(),
                start.len(),
                end.as_ptr().cast(),
                end.len(),
            );
        }
    }

    /// Physical size estimates use this lease's native database generation.
    /// They can change as background flushes or compactions complete.
    pub fn approximate_disk_size(&self, start: &[u8], end: &[u8]) -> Result<u64, BlobError> {
        self.database.approximate_disk_size(start, end)
    }

    /// Read committed bytes at this snapshot, including authoritative absence.
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BlobError> {
        let mut len = 0;
        let mut error = Err0::new();
        // SAFETY: the snapshot/read options/database and input slice are live.
        let data = unsafe {
            sys::rocksdb_get(
                self.database.db,
                self.read,
                key.as_ptr().cast(),
                key.len(),
                &mut len,
                error.as_mut(),
            )
        };
        if let Err(failure) = error.check("snapshot get") {
            if !data.is_null() {
                // SAFETY: ownership of any returned allocation belongs to us.
                unsafe { sys::rocksdb_free(data.cast()) };
            }
            return Err(failure);
        }
        if data.is_null() {
            return Ok(None);
        }
        // SAFETY: a successful get returns exactly len initialized bytes.
        let result = if len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec()
        };
        unsafe { sys::rocksdb_free(data.cast()) };
        Ok(Some(result))
    }

    /// Visit `[start, end)` in either direction. Bounds have identical meaning
    /// for forward and reverse iteration. A callback can stop before the limit.
    pub fn scan(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        limit: usize,
        visitor: &mut BoundedEntryVisitor<'_>,
    ) -> Result<(), BlobError> {
        if limit == 0 || end.is_some_and(|end| end <= start) {
            return Ok(());
        }
        // Give RocksDB the bounds before seeking, so it can avoid loading
        // unrelated data blocks. These options are local to this scan; other
        // readers of the immutable snapshot keep their own options.
        // SAFETY: the borrowed bound bytes and snapshot outlive both guards.
        let read = unsafe { sys::rocksdb_readoptions_create() };
        if read.is_null() {
            return Err(BlobError("snapshot read options returned null".into()));
        }
        let read = ReadOptions(read);
        let raw = unsafe {
            sys::rocksdb_readoptions_set_snapshot(read.0, self.raw);
            sys::rocksdb_readoptions_set_iterate_lower_bound(
                read.0,
                start.as_ptr().cast(),
                start.len(),
            );
            if let Some(end) = end {
                sys::rocksdb_readoptions_set_iterate_upper_bound(
                    read.0,
                    end.as_ptr().cast(),
                    end.len(),
                );
            }
            sys::rocksdb_create_iterator(self.database.db, read.0)
        };
        if raw.is_null() {
            return Err(BlobError("snapshot iterator returned null".into()));
        }
        let iterator = Entries {
            raw,
            _database: &self.database,
        };
        // SAFETY: the iterator owns its buffers until the next movement; no
        // callback can retain the borrowed slices. RAII covers early returns.
        unsafe {
            if reverse {
                // With an upper bound, SeekToLast starts strictly below it.
                sys::rocksdb_iter_seek_to_last(raw);
            } else {
                sys::rocksdb_iter_seek(raw, start.as_ptr().cast(), start.len());
            }
            let mut visited = 0;
            while sys::rocksdb_iter_valid(raw) != 0 && visited < limit {
                let mut key_len = 0;
                let mut value_len = 0;
                let key = sys::rocksdb_iter_key(raw, &mut key_len);
                let value = sys::rocksdb_iter_value(raw, &mut value_len);
                if key_len > isize::MAX as usize
                    || value_len > isize::MAX as usize
                    || (key.is_null() && key_len != 0)
                    || (value.is_null() && value_len != 0)
                {
                    return Err(BlobError("invalid snapshot iterator buffer".into()));
                }
                let key = if key_len == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(key.cast::<u8>(), key_len)
                };
                let value = if value_len == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(value.cast::<u8>(), value_len)
                };
                if key < start {
                    break;
                }
                if end.is_some_and(|end| key >= end) {
                    if !reverse {
                        break;
                    }
                } else {
                    visited += 1;
                    if !visitor(key, value)? || visited == limit {
                        break;
                    }
                }
                if reverse {
                    sys::rocksdb_iter_prev(raw);
                } else {
                    sys::rocksdb_iter_next(raw);
                }
            }
            let mut error = Err0::new();
            sys::rocksdb_iter_get_error(iterator.raw, error.as_mut());
            error.check("snapshot scan")
        }
    }
}
