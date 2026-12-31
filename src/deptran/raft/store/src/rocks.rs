//! RocksDB log/base through the maintained Rust crate.
//! Journal batches use RocksDB's WAL barrier. Segmented-WAL bases with synchronous
//! persistence disable the redundant RocksDB WAL and wait for a memtable flush;
//! async bases retain it for process-crash recovery after segment reclamation.
#![forbid(unsafe_code)]

use crate::{
    base::{Base, Op},
    journal::JournalPlacement,
};
use rocksdb::{DBCompressionType, FlushOptions, WriteBatch, WriteOptions, DB};
use std::{cell::Cell, io, marker::PhantomData, path::Path, sync::Arc, thread};

#[path = "../../../../../crates/mako-rocksdb-store/src/options.rs"]
mod options;

fn read_error(error: rocksdb::Error) -> io::Error {
    match error.kind() {
        rocksdb::ErrorKind::Corruption | rocksdb::ErrorKind::ColumnFamilyDropped => {
            io::Error::new(io::ErrorKind::InvalidData, error)
        }
        rocksdb::ErrorKind::Busy => io::Error::new(io::ErrorKind::WouldBlock, error),
        _ => io::Error::other(error),
    }
}

/// A memory-pressure sync must not take another direct writer's lock.
/// Closing the base revokes this handle and waits out an in-flight sync
/// before releasing the journal directory lease.
#[derive(Clone)]
pub struct WalBarrier(Arc<std::sync::Mutex<Option<Arc<DB>>>>);

impl WalBarrier {
    pub fn sync(&self) -> io::Result<()> {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = guard.as_ref() {
            db.flush_wal(true).map_err(io::Error::other)?;
        }
        Ok(())
    }
}

/// A RocksDB base. Not `Sync`; one owner (the applier, or recovery).
pub struct RocksBase {
    db: Arc<DB>,
    wal: Option<WalBarrier>,
    rotation: Option<thread::JoinHandle<io::Result<()>>>,
    wopts: WriteOptions,
    sync_writes: bool,
    journal: bool,
    local_journal: bool,
    _not_sync: PhantomData<Cell<()>>,
}

impl RocksBase {
    /// Create a new base, or reopen an existing one without replacing missing data.
    pub fn open(path: &Path, create: bool) -> io::Result<Self> {
        Self::open_with_sync_writes(path, create, true)
    }

    pub fn open_with_sync_writes(path: &Path, create: bool, sync_writes: bool) -> io::Result<Self> {
        Self::open_policy(
            path,
            create,
            sync_writes,
            false,
            &JournalPlacement::Local,
            false,
        )
    }

    /// Shared local/Raft log: RocksDB WAL owns the persistence barrier.
    pub fn open_journal(path: &Path, create: bool, sync_writes: bool) -> io::Result<Self> {
        Self::open_policy(
            path,
            create,
            sync_writes,
            true,
            &JournalPlacement::Local,
            false,
        )
    }

    pub(crate) fn placed_journal(
        path: &Path,
        create: bool,
        sync_writes: bool,
        bound: &JournalPlacement,
    ) -> io::Result<Self> {
        Self::open_policy(path, create, sync_writes, true, bound, false)
    }

    pub(crate) fn inspect_journal(
        path: &Path,
        sync_writes: bool,
        bound: &JournalPlacement,
    ) -> io::Result<Self> {
        Self::open_policy(path, false, sync_writes, true, bound, true)
    }

    fn open_policy(
        path: &Path,
        create: bool,
        sync_writes: bool,
        journal: bool,
        bound: &JournalPlacement,
        read_only: bool,
    ) -> io::Result<Self> {
        let mut options = options::database().map_err(read_error)?;
        options.create_if_missing(create);
        options.set_error_if_exists(create);
        // Preserve the ingest policy: 64 MiB buffers, four buffers, no compression.
        options.set_write_buffer_size(64 << 20);
        options.set_max_write_buffer_number(4);
        options.set_compression_type(DBCompressionType::None);
        if journal && matches!(bound, JournalPlacement::Local) {
            // Discard an incomplete final batch after a crash. The default
            // point-in-time mode can also silently lose intact later commits.
            options.set_paranoid_checks(true);
            options.set_wal_recovery_mode(rocksdb::DBRecoveryMode::TolerateCorruptedTailRecords);
        }
        let db = match bound {
            JournalPlacement::Local if read_only => {
                DB::open_for_read_only(&options, path, false).map_err(read_error)?
            }
            JournalPlacement::Local => DB::open(&options, path).map_err(read_error)?,
            #[cfg(feature = "s3-sim")]
            JournalPlacement::Simulation(scope) | JournalPlacement::ReopenSimulation(scope) => {
                if !journal || !sync_writes {
                    return Err(io::Error::other("invalid journal WAL policy"));
                }
                options.set_use_fsync(true);
                options.set_paranoid_checks(true);
                options.set_track_and_verify_wals_in_manifest(true);
                options.set_wal_recovery_mode(rocksdb::DBRecoveryMode::AbsoluteConsistency);
                if read_only {
                    scope.inspect_journal(path, options)
                } else {
                    scope.open_journal(path, options, create)
                }?
            }
        };
        let mut wopts = WriteOptions::default();
        wopts.disable_wal(sync_writes && !journal);
        wopts.set_sync(sync_writes && journal);
        let db = Arc::new(db);
        let wal = (journal && !sync_writes && !read_only)
            .then(|| WalBarrier(Arc::new(std::sync::Mutex::new(Some(db.clone())))));
        Ok(Self {
            db, wal,
            rotation: None,
            wopts,
            sync_writes,
            journal,
            local_journal: journal && matches!(bound, JournalPlacement::Local),
            _not_sync: PhantomData,
        })
    }

    fn check_rotation(&mut self) -> io::Result<()> {
        if self
            .rotation
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            self.finish_rotation()?;
        }
        Ok(())
    }

    fn finish_rotation(&mut self) -> io::Result<()> {
        if let Some(worker) = self.rotation.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("journal flush worker panicked"))??;
        }
        Ok(())
    }
}

impl Drop for RocksBase {
    fn drop(&mut self) {
        // A subsequent open must never race a DB handle from the previous
        // owner. Join before the journal directory lease is released.
        if let Some(wal) = &self.wal {
            wal.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        let _ = self.finish_rotation();
    }
}

impl Base for RocksBase {
    fn persist(&mut self, ops: &[Op]) -> io::Result<()> {
        self.write(ops)?;
        if self.journal {
            Ok(())
        } else {
            self.flush()
        }
    }

    fn write(&mut self, ops: &[Op]) -> io::Result<()> {
        self.check_rotation()?;
        let mut batch = WriteBatch::default();
        for op in ops {
            match op {
                Op::Put(key, value) => batch.put(key, value),
                Op::DeleteRange(start, end) => batch.delete_range(start, end),
            }
        }
        self.db
            .write_opt(batch, &self.wopts)
            .map_err(io::Error::other)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.finish_rotation()?;
        let mut options = FlushOptions::default();
        options.set_wait(self.sync_writes || self.journal);
        self.db.flush_opt(&options).map_err(io::Error::other)
    }

    fn checkpoint_barrier(&mut self) -> io::Result<()> {
        if !self.local_journal {
            return self.flush();
        }
        // A local journal always has a WAL. A sync write has already
        // persisted the atomic image reference and range deletion. Even in
        // async mode, sync that WAL here before the old image is retired.
        if !self.sync_writes {
            self.db.flush_wal(true).map_err(io::Error::other)?;
        }
        // Rotation saves work at the next open. Even wait=false can block
        // *before* rotation while RocksDB waits for L0 compaction. Coalesce
        // requests behind one worker. The synchronous WAL barrier above
        // covers every cut, including those that share this rotation.
        self.check_rotation()?;
        if self.rotation.is_none() {
            let db = Arc::clone(&self.db);
            self.rotation = Some(thread::Builder::new().name("journal-rotate".into()).spawn(
                move || {
                    let mut options = FlushOptions::default();
                    options.set_wait(false);
                    db.flush_opt(&options).map_err(io::Error::other)
                },
            )?);
        }
        Ok(())
    }

    fn pending_wal(&self) -> Option<WalBarrier> {
        self.wal.clone()
    }

    fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.db.get(key).map_err(read_error)
    }

    fn entries(&self, start: &[u8]) -> io::Result<crate::base::Rows<'_>> {
        let mut options = rocksdb::ReadOptions::default();
        options.fill_cache(false);
        options.set_iterate_upper_bound(b"f");
        let mode = rocksdb::IteratorMode::From(start, rocksdb::Direction::Forward);
        Ok(Box::new(self.db.iterator_opt(mode, options).map(|row| row.map_err(read_error))))
    }

    fn rows(&self) -> io::Result<crate::base::Rows<'_>> {
        let mut options = rocksdb::ReadOptions::default();
        options.fill_cache(false);
        let rows = self.db.iterator_opt(rocksdb::IteratorMode::Start, options);
        Ok(Box::new(rows.map(|row| row.map_err(read_error))))
    }

    fn scan(&self, prefix: &[u8]) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut out = Vec::new();
        let mut iterator = self.db.raw_iterator();
        iterator.seek(prefix);
        while let Some((key, value)) = iterator.item() {
            if !key.starts_with(prefix) {
                break;
            }
            out.push((key.to_vec(), value.to_vec()));
            iterator.next();
        }
        iterator.status().map_err(read_error)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn checkpoint_publication_and_following_writes_do_not_wait_for_compaction() {
        for sync in [true, false] {
            let dir =
                std::env::temp_dir().join(format!("raft-compaction-{}-{sync}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let mut base = RocksBase::open_journal(&dir.join("journal"), true, sync).unwrap();
            let (entered, compacting) = mpsc::channel();
            let (release, pause) = mpsc::channel();
            let mut opts = options::database().unwrap();
            opts.create_if_missing(true);
            opts.set_level_zero_file_num_compaction_trigger(2);
            opts.set_level_zero_slowdown_writes_trigger(3);
            opts.set_level_zero_stop_writes_trigger(4);
            let mut first = Some(entered);
            opts.set_compaction_filter("pause", move |_: u32, _: &[u8], _: &[u8]| {
                if let Some(tx) = first.take() {
                    let _ = tx.send(());
                    let _ = pause.recv_timeout(Duration::from_secs(20));
                }
                rocksdb::CompactionDecision::Keep
            });
            // Two overlapping L0 files start compaction. A third would
            // slow writers, so manual flush waits even with wait=false.
            base.db = DB::open(&opts, dir.join("blocked")).unwrap().into();
            for n in 0..2 {
                // Use a range in each file. Single-key files can move
                // trivially even when they have different versions of one key.
                base.db.put(b"first", [n]).unwrap();
                base.db.put(b"last", [n]).unwrap();
                base.db.flush().unwrap();
            }
            compacting.recv_timeout(Duration::from_secs(10)).unwrap();
            let (done, progress) = mpsc::channel();
            let published = std::thread::scope(|scope| {
                let owner = &mut base;
                scope.spawn(move || {
                    for n in 1..=8 {
                        owner.persist(&[Op::Put(b"cut".to_vec(), vec![n])]).unwrap();
                        owner.checkpoint_barrier().unwrap();
                        owner
                            .persist(&[Op::Put(b"vote".to_vec(), vec![n])])
                            .unwrap();
                    }
                    done.send(()).unwrap();
                });
                let result = progress.recv_timeout(Duration::from_secs(2));
                release.send(()).unwrap();
                result
            });
            assert_eq!(base.get(b"vote").unwrap(), Some(vec![8]));
            if published.is_ok() {
                // The deferred rotation must actually run after L0 drains.
                base.finish_rotation().unwrap();
                assert_eq!(
                    base.db
                        .property_int_value("rocksdb.num-entries-active-mem-table")
                        .unwrap(),
                    Some(0)
                );
            }
            drop(base);
            let db = DB::open(&options::database().unwrap(), dir.join("blocked")).unwrap();
            assert_eq!(db.get(b"cut").unwrap(), Some(vec![8]));
            drop(db);
            std::fs::remove_dir_all(&dir).unwrap();
            assert!(
                published.is_ok(),
                "sync={sync}, publication blocked by L0 compaction"
            );
        }
    }

    #[test]
    fn rotation_error_is_reported_before_writing_another_vote() {
        let dir = std::env::temp_dir().join(format!("raft-rotation-error-{}", std::process::id()));
        let mut base = RocksBase::open_journal(&dir, true, true).unwrap();
        let failed = thread::spawn(|| Err(io::Error::other("injected flush failure")));
        while !failed.is_finished() {
            thread::yield_now();
        }
        base.rotation = Some(failed);
        let err = base
            .persist(&[Op::Put(b"vote".to_vec(), vec![1])])
            .unwrap_err();
        assert_eq!(err.to_string(), "injected flush failure");
        assert_eq!(base.get(b"vote").unwrap(), None);
        drop(base);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
