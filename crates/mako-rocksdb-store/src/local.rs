//! Row persistence with an external, ordered journal. Only a checked direct
//! owner can bind it. Until then (including bootstrap and replay), and after
//! handoff, the normal synchronous row WAL remains enabled.
use super::{error, versioned::Timestamp, BlobError, Mutex, Options, RocksBlobs, WriteBatch};
use rocksdb::WriteBufferManager;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, MutexGuard};

type Barrier = Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>;

pub(super) struct Rows {
    buffers: WriteBufferManager,
    state: Mutex<State>,
    manual: AtomicUsize,
}

#[derive(Default)]
pub(super) struct State {
    barrier: Option<Barrier>,
    dirty: bool,
    // The logical mark can run ahead of the atomic row image. Only the
    // covered mark permits an independent MANIFEST low edit.
    history: Timestamp,
    covered: Timestamp,
}

impl State {
    fn drain(&mut self, rows: &RocksBlobs) -> Result<(), BlobError> {
        if self.dirty {
            let sync = self.barrier.as_ref().expect("dirty rows have a journal");
            sync()?;
            rows.flush_families()?;
            self.covered = self.history;
            self.dirty = false;
        }
        Ok(())
    }
}

impl Rows {
    // RocksDB's single write queue checks pending flush requests at the
    // beginning of the next write (DBImpl::PreprocessWrite). Count allocated
    // arenas across *all* families, well below even one 64 MiB skiplist's
    // switch point and below the manager's own pressure threshold. An
    // oversized batch can cross both limits at once. Serialize the check
    // with the next write and drain first, including after a failed barrier.
    pub(super) const FAMILY_BYTES: usize = 64 << 20;
    const DRAIN: usize = Self::FAMILY_BYTES / 2;

    pub(super) fn configure(options: &mut Options) -> Result<Self, BlobError> {
        // No independent error-recovery or destructor flush. Clean close is
        // explicit. Publish all row families and their receipt together.
        *options = options
            .get_options_from_string("avoid_flush_during_shutdown=true;max_bgerror_resume_count=0")
            .map_err(error)?;
        options.set_atomic_flush(true);
        // One HIGH flush and up to two LOW compactions. Under L0 pressure
        // metadata can progress alongside a long-running data compaction.
        options.set_max_background_jobs(3);
        options.set_max_total_wal_size(u64::MAX);
        let buffers = WriteBufferManager::new_write_buffer_manager(4 * Self::FAMILY_BYTES, false);
        options.set_write_buffer_manager(&buffers);
        Ok(Self {
            buffers,
            state: Mutex::default(),
            manual: AtomicUsize::new(0),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, BlobError> {
        self.state
            .lock()
            .map_err(|_| BlobError::storage("row flush lock poisoned".into()))
    }

    pub(super) fn write(&self, rows: &RocksBlobs, batch: WriteBatch) -> Result<(), BlobError> {
        let mut state = self.lock()?;
        if state.barrier.is_none() {
            return rows.db.write_opt(batch, &rows.write).map_err(error);
        }
        if self.buffers.get_usage() >= Self::DRAIN {
            state.drain(rows)?;
        }
        // CompactRange can switch memtables while this write is running.
        // Its registration and our check are serialized by the row lock.
        if self.manual.load(Ordering::Acquire) != 0 {
            let force = state.barrier.as_ref().expect("bound journal");
            force()?;
        }
        state.dirty = true;
        rows.db.write_without_wal(batch).map_err(error)
    }
}

pub(super) struct Manual<'a>(&'a Rows);

impl Drop for Manual<'_> {
    fn drop(&mut self) {
        self.0.manual.fetch_sub(1, Ordering::Release);
    }
}

impl RocksBlobs {
    /// Bind only after ownership and prefix validation, before direct writes.
    pub fn bind_local_journal(&self, barrier: Barrier) -> Result<bool, BlobError> {
        let Some(local) = &self.local else {
            return Ok(false);
        };
        let mut state = local.lock()?;
        if state.barrier.is_some() {
            return Err(BlobError::storage("row journal already bound".into()));
        }
        // Start with no queued switches from synchronous recovery.
        self.flush_families()?;
        state.barrier = Some(barrier);
        Ok(true)
    }

    /// Finish a structural operation. Retiring also restores the row WAL.
    pub fn flush_local(&self, retire: bool) -> Result<(), BlobError> {
        if let Some(local) = &self.local {
            let mut state = local.lock()?;
            state.drain(self)?;
            if retire {
                state.barrier = None;
            }
        }
        Ok(())
    }

    // A checkpoint or a new family can itself switch memtables.
    pub(super) fn before_flush(&self) -> Result<Option<MutexGuard<'_, State>>, BlobError> {
        let Some(local) = &self.local else {
            return Ok(None);
        };
        let mut state = local.lock()?;
        state.drain(self)?;
        Ok(Some(state))
    }

    // A bound owner has just drained all dirty families. Synchronous
    // recovery writes also need an explicit flush before a checkpoint.
    pub(super) fn flushed(&self) -> Result<Option<MutexGuard<'_, State>>, BlobError> {
        let guard = self.before_flush()?;
        if guard.as_ref().is_none_or(|state| state.barrier.is_none()) {
            self.flush_families()?;
        }
        Ok(guard)
    }

    // Do not hold the row lock across the actual range rewrite. Until the
    // last such operation returns every new batch must already be covered
    // when it enters RocksDB, including between two manual passes.
    pub(super) fn before_compaction(&self) -> Result<Option<Manual<'_>>, BlobError> {
        let _journal = self.before_flush()?;
        Ok(self.local.as_ref().map(|local| {
            local.manual.fetch_add(1, Ordering::Relaxed);
            Manual(local)
        }))
    }

    /// Record a logical history cutoff after the batch containing it.
    /// Unbound writes already use the synchronous row WAL. A drain racing
    /// publication can only leave the marker more durable than necessary.
    pub fn publish_history(&self, cutoff: Timestamp) -> Result<(), BlobError> {
        if let Some(local) = &self.local {
            let mut state = local.lock()?;
            state.history = cutoff;
            if !state.dirty {
                state.covered = cutoff;
            }
        } else {
            self.sync_wal()?;
        }
        Ok(())
    }

    /// Cap physical history collection at the last durable marker. A
    /// concurrent flush can only advance this limit.
    pub fn covered_history(&self, cutoff: Timestamp) -> Result<Timestamp, BlobError> {
        match &self.local {
            Some(local) => Ok(cutoff.min(local.lock()?.covered)),
            None => Ok(cutoff),
        }
    }

    pub fn supports_local_journal(&self) -> bool {
        self.local.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{versioned::Put, BlobOp, BlockLayout, Durability};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn put(db: &RocksBlobs, n: u8, value: &[u8]) -> Result<(), BlobError> {
        let timestamp = u128::from(n).to_be_bytes();
        db.write_versioned(
            &[
                Put {
                    family: "default",
                    key: b"left",
                    value,
                    timestamp,
                },
                Put {
                    family: "other",
                    key: b"right",
                    value: &[n],
                    timestamp,
                },
            ],
            "meta",
            &[BlobOp::Put {
                key: b"receipt",
                val: &[n],
            }],
        )
    }

    fn check(db: &RocksBlobs, n: u8) {
        for (family, key) in [
            ("default", b"left".as_slice()),
            ("other", b"right".as_slice()),
        ] {
            db.read_at(family, key, [255; 16], |v| assert_eq!(v.unwrap()[0], n))
                .unwrap();
        }
        assert_eq!(db.get_cf("meta", b"receipt").unwrap(), Some(vec![n]));
    }

    #[test]
    fn pressure_checkpoint_compaction_and_drop_cannot_bypass_a_failed_barrier() {
        let root = std::env::temp_dir().join(format!("mako-flush-gate-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("db");
        let db = RocksBlobs::open_rows(
            &path,
            "meta",
            Durability::Journal,
            BlockLayout::Default,
            true,
        )
        .unwrap();
        db.ensure_metadata("meta", BlockLayout::Default).unwrap();
        db.ensure_family("other").unwrap();
        put(&db, 1, &[1]).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        assert!(db
            .bind_local_journal(Arc::new(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                Err(std::io::Error::other("injected journal sync failure"))
            }))
            .unwrap());
        // A single oversized batch can request a memtable switch. The next
        // writer must encounter the barrier before entering native Write.
        put(&db, 2, &vec![2; 65 << 20]).unwrap();
        check(&db, 2);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(put(&db, 3, &[3]).is_err());
        assert!(db.checkpoint(&root.join("image")).is_err());
        assert!(db.compact_history("default").is_err());
        assert!(db.flush_history("meta").is_err());
        assert!(db.sync_wal().is_err());
        assert!(db.flush_local(true).is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 6);
        assert!(!root.join("image").exists());
        check(&db, 2);
        drop(db);
        let recovered =
            RocksBlobs::open_rows(&path, "meta", Durability::Sync, BlockLayout::Default, false)
                .unwrap();
        check(&recovered, 1);
        drop(recovered);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pressure_flushes_complete_batches_and_handoff_restores_the_row_wal() {
        let root = std::env::temp_dir().join(format!("mako-flush-handoff-{}", std::process::id()));
        let db = RocksBlobs::open_rows(
            &root,
            "meta",
            Durability::Journal,
            BlockLayout::Default,
            true,
        )
        .unwrap();
        db.ensure_metadata("meta", BlockLayout::Default).unwrap();
        db.ensure_family("other").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        assert!(db
            .bind_local_journal(Arc::new(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }))
            .unwrap());
        put(&db, 1, &vec![1; Rows::DRAIN + 1]).unwrap();
        put(&db, 2, &[2]).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        check(
            &RocksBlobs::inspect_rows(&root, "meta", BlockLayout::Default).unwrap(),
            1,
        );
        check(&db, 2);
        db.flush_local(true).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        check(
            &RocksBlobs::inspect_rows(&root, "meta", BlockLayout::Default).unwrap(),
            2,
        );
        put(&db, 3, &[3]).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        check(
            &RocksBlobs::inspect_rows(&root, "meta", BlockLayout::Default).unwrap(),
            3,
        );
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
