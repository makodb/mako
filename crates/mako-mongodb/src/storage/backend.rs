//! Storage handles used by document execution. The production implementation
//! retains STO certification and durable application; the optional memory
//! implementation exercises the same callers without filesystem I/O.
use std::{path::Path, sync::Arc};
use sto_rocksdb::{BlockLayout, Command, Error, Position, RequestId, Result};

#[cfg(any(test, feature = "test-memory"))]
mod memory;
#[cfg(test)]
mod tests;

const TABLE: &str = "mako.mongodb.v1";
const LOCAL_CLIENT: u64 = 0x4d4f4e474f303031;

pub(crate) enum Database {
    Rocks(Arc<sto_rocksdb::Database>),
    #[cfg(any(test, feature = "test-memory"))]
    Memory(Arc<memory::Memory>),
}

pub struct Worker(WorkerKind);

enum WorkerKind {
    Rocks {
        database: Arc<sto_rocksdb::Database>,
        worker: sto_rocksdb::Worker,
    },
    #[cfg(any(test, feature = "test-memory"))]
    Memory(memory::Worker),
}

pub(crate) struct Transaction<'worker> {
    inner: TransactionKind<'worker>,
    pub(super) logical_write: bool,
    failed: bool,
}

enum TransactionKind<'worker> {
    Rocks {
        database: &'worker Arc<sto_rocksdb::Database>,
        transaction: sto_rocksdb::Transaction<'worker>,
    },
    #[cfg(any(test, feature = "test-memory"))]
    Memory(memory::Transaction),
}

#[derive(Clone)]
pub(crate) enum ReadSnapshot {
    Rocks(sto_rocksdb::ReadSnapshot),
    #[cfg(any(test, feature = "test-memory"))]
    Memory(memory::ReadSnapshot),
}

pub(crate) enum DiskUsage {
    Rocks(sto_rocksdb::DiskUsage),
    #[cfg(any(test, feature = "test-memory"))]
    Memory,
}

fn request(index: u64) -> RequestId {
    RequestId {
        client: LOCAL_CLIENT,
        sequence: index,
    }
}

fn next_index(database: &sto_rocksdb::Database) -> Result<u64> {
    database
        .applied()?
        .index
        .checked_add(1)
        .ok_or(Error::VersionExhausted)
}

impl Database {
    pub(super) fn open(path: impl AsRef<Path>) -> Result<(Self, u64)> {
        let database =
            sto_rocksdb::Database::open_with_layout(path, 1, true, BlockLayout::LargeValues)?;
        if database.lookup_table(TABLE)?.is_none() {
            let index = next_index(&database)?;
            let command = Command::create_table(1, request(index), TABLE.to_owned())?.encode()?;
            database.apply(Position { index, term: 1 }, &command)?;
        }
        let table = database
            .lookup_table(TABLE)?
            .ok_or(Error::InvalidState("missing document storage table"))?
            .id;
        Ok((Self::Rocks(database), table))
    }

    #[cfg(any(test, feature = "test-memory"))]
    pub(super) fn in_memory() -> (Self, u64) {
        (Self::Memory(Arc::new(memory::Memory::new())), 1)
    }

    pub(super) fn flush(&self, retain_files: bool) -> Result<Option<sto_rocksdb::FileRetention>> {
        match self {
            Self::Rocks(database) => database.flush(retain_files),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory(_) => Ok(None),
        }
    }

    pub(super) fn attach_worker(&self) -> Result<Worker> {
        Ok(Worker(match self {
            Self::Rocks(database) => WorkerKind::Rocks {
                database: Arc::clone(database),
                worker: database.attach_worker()?,
            },
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory(database) => WorkerKind::Memory(database.attach_worker()?),
        }))
    }

    pub(super) fn check_worker(&self, worker: &Worker) -> Result<()> {
        let matches = match (self, &worker.0) {
            (
                Self::Rocks(database),
                WorkerKind::Rocks {
                    database: owner, ..
                },
            ) => Arc::ptr_eq(database, owner),
            #[cfg(any(test, feature = "test-memory"))]
            (Self::Memory(database), WorkerKind::Memory(worker)) => worker.belongs_to(database),
            #[cfg(any(test, feature = "test-memory"))]
            _ => false,
        };
        if matches {
            Ok(())
        } else {
            Err(Error::InvalidState(
                "worker belongs to another document store",
            ))
        }
    }

    #[cfg(test)]
    pub(super) fn applied(&self) -> Result<Position> {
        match self {
            Self::Rocks(database) => database.applied(),
            Self::Memory(database) => database.applied(),
        }
    }

    #[cfg(test)]
    pub(super) fn checkpoint(&self, path: &Path) -> Result<sto_rocksdb::Checkpoint> {
        match self {
            Self::Rocks(database) => database.checkpoint(path),
            Self::Memory(_) => Err(Error::InvalidState(
                "memory backend has no durable checkpoints",
            )),
        }
    }

    pub(super) fn disk_usage(&self, table: u64) -> Result<DiskUsage> {
        match self {
            Self::Rocks(database) => database.disk_usage(table).map(DiskUsage::Rocks),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory(_) if table == 1 => Ok(DiskUsage::Memory),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory(_) => Err(Error::UnknownTable(table)),
        }
    }

    pub(super) fn filesystem_usage(&self) -> Result<sto_rocksdb::FileSystemUsage> {
        match self {
            Self::Rocks(database) => database.filesystem_usage(),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory(_) => Err(Error::InvalidState("memory backend has no filesystem")),
        }
    }
}

impl DiskUsage {
    pub(super) fn reclaimable(
        &self,
        start: &[u8],
        end: &[u8],
        proceed: impl FnMut() -> bool,
    ) -> Result<Option<u64>> {
        match self {
            Self::Rocks(usage) => usage.reclaimable(start, end, proceed),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory => Ok(Some(0)),
        }
    }

    pub(super) fn compact_range(&self, start: &[u8], end: &[u8]) -> Result<()> {
        match self {
            Self::Rocks(usage) => usage.compact_range(start, end),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory => Ok(()),
        }
    }

    pub(crate) fn range(&self, start: &[u8], end: &[u8]) -> Result<u64> {
        match self {
            Self::Rocks(usage) => usage.range(start, end),
            #[cfg(any(test, feature = "test-memory"))]
            Self::Memory => {
                if start.len() > sto_rocksdb::MAX_KEY_BYTES
                    || end.len() > sto_rocksdb::MAX_KEY_BYTES
                {
                    return Err(Error::TooLarge);
                }
                Ok(0)
            }
        }
    }
}

impl Worker {
    pub(crate) fn begin(&mut self) -> Result<Transaction<'_>> {
        self.begin_mode(false)
    }

    pub(crate) fn begin_snapshot_read(&mut self) -> Result<Transaction<'_>> {
        self.begin_mode(true)
    }

    fn begin_mode(&mut self, read_only: bool) -> Result<Transaction<'_>> {
        let inner = match &mut self.0 {
            WorkerKind::Rocks { database, worker } => TransactionKind::Rocks {
                database,
                transaction: if read_only {
                    worker.begin_snapshot_read()?
                } else {
                    worker.begin()?
                },
            },
            #[cfg(any(test, feature = "test-memory"))]
            WorkerKind::Memory(worker) => TransactionKind::Memory(worker.begin(read_only)?),
        };
        Ok(Transaction {
            inner,
            logical_write: false,
            failed: false,
        })
    }
}

// Keep all command and index callers on these handles. The memory variant is
// absent from ordinary production builds, so dispatch then has only one arm.
macro_rules! dispatch {
    ($self:ident, $method:ident $(, $argument:expr)*) => {
        match &mut $self.inner {
            TransactionKind::Rocks { transaction, .. } => transaction.$method($($argument),*),
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(transaction) => transaction.$method($($argument),*),
        }
    };
}

impl Transaction<'_> {
    pub(crate) fn position(&self) -> Position {
        match &self.inner {
            TransactionKind::Rocks { transaction, .. } => transaction.position(),
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(transaction) => transaction.position(),
        }
    }

    pub(crate) fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        dispatch!(self, get, table, key)
    }
    pub(crate) fn get_read_only(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        dispatch!(self, get_read_only, table, key)
    }
    // Catalog and document records, database epochs and the private
    // authorization catalogs represent logical changes. A failed insert
    // may still durably reserve a record address. Its counter, index
    // maintenance and cleanup state must not advance replica time.
    fn note_write(&mut self, key: &[u8]) {
        self.logical_write |= matches!(key.first(), Some(0 | 1 | 3 | 14 | 15));
    }

    pub(crate) fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.note_write(key);
        dispatch!(self, put, table, key, value)
    }
    pub(crate) fn insert(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.note_write(key);
        dispatch!(self, insert, table, key, value)
    }
    pub(crate) fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.note_write(key);
        dispatch!(self, delete, table, key)
    }
    pub(crate) fn scan(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        dispatch!(self, scan, table, start, end, limit)
    }
    pub(crate) fn visit_read_only(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        dispatch!(self, visit_read_only, table, start, end, reverse, visitor)
    }

    pub(crate) fn capture_read_snapshot(&mut self) -> Result<ReadSnapshot> {
        match &mut self.inner {
            TransactionKind::Rocks { transaction, .. } => {
                transaction.capture_read_snapshot().map(ReadSnapshot::Rocks)
            }
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(transaction) => transaction
                .capture_read_snapshot()
                .map(ReadSnapshot::Memory),
        }
    }

    pub(crate) fn replace_read_snapshot(
        &mut self,
        snapshot: Option<ReadSnapshot>,
    ) -> Result<Option<ReadSnapshot>> {
        let result = match (&mut self.inner, snapshot) {
            (TransactionKind::Rocks { transaction, .. }, None) => transaction
                .replace_read_snapshot(None)
                .map(|old| old.map(ReadSnapshot::Rocks)),
            (TransactionKind::Rocks { transaction, .. }, Some(ReadSnapshot::Rocks(snapshot))) => {
                transaction
                    .replace_read_snapshot(Some(snapshot))
                    .map(|old| old.map(ReadSnapshot::Rocks))
            }
            #[cfg(any(test, feature = "test-memory"))]
            (TransactionKind::Memory(transaction), None) => transaction
                .replace_read_snapshot(None)
                .map(|old| old.map(ReadSnapshot::Memory)),
            #[cfg(any(test, feature = "test-memory"))]
            (TransactionKind::Memory(transaction), Some(ReadSnapshot::Memory(snapshot))) => {
                transaction
                    .replace_read_snapshot(Some(snapshot))
                    .map(|old| old.map(ReadSnapshot::Memory))
            }
            #[cfg(any(test, feature = "test-memory"))]
            _ => Err(Error::InvalidState("snapshot belongs to another backend")),
        };
        self.failed |= result.is_err();
        result
    }

    pub(crate) fn has_read_snapshot(&self) -> bool {
        match &self.inner {
            TransactionKind::Rocks { transaction, .. } => transaction.has_read_snapshot(),
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(transaction) => transaction.has_read_snapshot(),
        }
    }

    pub(crate) fn rollback(self) {
        match self.inner {
            TransactionKind::Rocks { transaction, .. } => transaction.rollback(),
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(_) => {}
        }
    }

    pub(crate) fn commit(self) -> Result<()> {
        self.finish(false)
    }

    pub(crate) fn complete_read_only(self) -> Result<()> {
        self.finish(true)
    }

    fn finish(self, read_only: bool) -> Result<()> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        match self.inner {
            TransactionKind::Rocks {
                database,
                transaction,
            } => {
                let index = if read_only {
                    transaction.position().index
                } else {
                    next_index(database)?
                };
                let mut prepared = transaction.prepare(request(index))?;
                prepared.certify()?;
                if read_only || prepared.is_read_only() {
                    prepared.complete_read_only()?;
                } else {
                    let bytes = prepared.take_bytes()?;
                    prepared.mark_submitted()?;
                    prepared.mark_committed()?;
                    if let Err(error) = database.apply(Position { index, term: 1 }, &bytes) {
                        let _ = prepared.mark_apply_failed();
                        return Err(error);
                    }
                    prepared.complete_applied()?;
                }
                Ok(())
            }
            #[cfg(any(test, feature = "test-memory"))]
            TransactionKind::Memory(transaction) => transaction.commit(read_only),
        }
    }
}
