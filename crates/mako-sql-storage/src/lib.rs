//! Logical SQL trees over a transactional key-value session.
//!
//! The caller supplies a stable read view, read-your-writes, dependency tracking,
//! atomic transaction completion, and private savepoints. This crate owns no
//! engine, threads, transaction manager, SQLite pages or WAL. Comparisons belong
//! to the SQL frontend, including its collations and numeric ordering.
#![forbid(unsafe_code)]

mod capacity;
mod catalog_writer;
mod codec;
mod database;
mod integrity;
mod payload;
mod rebuild;
mod record_writer;
mod tree;
mod verified;

pub use capacity::{PageUsage, MAX_PAGE_COUNT};
pub use catalog_writer::CatalogWriter;
pub use codec::MAX_RECORD_BYTES;
pub use database::{AutoVacuum, Database, ImportFormat, ImportTree, JournalPolicy, Kind, Tree};
pub use record_writer::RecordWriter;
pub use tree::{Record, RecordStream, Seek, SeekPath};

/// Globally unique within the database, even across failed or rolled-back work.
/// The Mako provider uses the transaction identity followed by a monotone local
/// allocation counter. All-zero is reserved for a tree's root node.
pub type Id = [u8; 32];
pub type Rows = Vec<(Vec<u8>, Vec<u8>)>;
pub type Result<T, E> = std::result::Result<T, Error<E>>;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Backend(E),
    Corrupt(&'static str),
    Invalid(&'static str),
    Limit(&'static str),
    Full,
    OutOfMemory,
    MissingTree,
    Cleanup {
        operation: Box<Self>,
        cleanup: Box<Self>,
    },
}
impl<E: std::fmt::Display> std::fmt::Display for Error<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backend(e) => write!(f, "SQL storage backend: {e}"),
            Self::Corrupt(e) => write!(f, "corrupt SQL storage: {e}"),
            Self::Invalid(e) => write!(f, "invalid SQL storage operation: {e}"),
            Self::Limit(e) => write!(f, "SQL storage limit: {e}"),
            Self::OutOfMemory => f.write_str("SQL storage allocation failed"),
            Self::Full => f.write_str("SQL database page limit reached"),
            Self::MissingTree => f.write_str("SQL tree does not exist"),
            Self::Cleanup { operation, cleanup } => {
                write!(f, "{operation}; cleanup failed: {cleanup}")
            }
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for Error<E> {}

pub trait Read {
    type Error;
    fn get(&mut self, key: &[u8]) -> std::result::Result<Option<Vec<u8>>, Self::Error>;
    /// Up to `limit` rows in ascending byte-key order, strictly within prefix.
    /// A short page means that the range is exhausted. Must retain range and
    /// absence dependencies, including an empty result.
    fn scan_prefix(
        &mut self,
        prefix: &[u8],
        limit: usize,
    ) -> std::result::Result<Rows, Self::Error> {
        self.scan_prefix_after(prefix, None, limit)
    }
    /// The same certified prefix scan, starting strictly after `after` when
    /// present. `after` must be a key from the preceding page for this prefix.
    /// Pagination retains the original transaction and private writes.
    fn scan_prefix_after(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> std::result::Result<Rows, Self::Error>;
    /// Certified prefix scan for consumers that can accept partial batches.
    /// Return up to 64 rows. The optional inclusive upper bound is a key
    /// expected in this view. An empty batch signals range exhaustion. The
    /// default bounds collections even with legacy 1 MiB object values.
    fn scan_prefix_batch(
        &mut self,
        prefix: &[u8],
        after: Option<&[u8]>,
        through: Option<&[u8]>,
    ) -> std::result::Result<Rows, Self::Error> {
        let mut rows = self.scan_prefix_after(prefix, after, 16)?;
        if let Some(end) = through {
            rows.truncate(rows.partition_point(|(key, _)| key.as_slice() <= end));
        }
        Ok(rows)
    }
}

pub trait Write: Read {
    type Mark: Copy;
    /// Connection-local allocation ceiling for the currently selected catalog.
    /// This setting is independent of transaction and savepoint rollback.
    fn maximum_pages(&self) -> u32 {
        MAX_PAGE_COUNT
    }
    fn put(&mut self, key: &[u8], value: &[u8]) -> std::result::Result<(), Self::Error>;
    fn delete(&mut self, key: &[u8]) -> std::result::Result<(), Self::Error>;
    /// Return a fresh, nonzero object ID. New payloads rely on the absence
    /// of any previous object with this ID in the tree generation.
    /// Never reuse an ID after rollback, including rollback of an outer mark.
    fn allocate_id(&mut self) -> std::result::Result<Id, Self::Error>;
    fn savepoint(&mut self) -> std::result::Result<Self::Mark, Self::Error>;
    fn rollback_to(&mut self, mark: Self::Mark) -> std::result::Result<(), Self::Error>;
    fn release(&mut self, mark: Self::Mark) -> std::result::Result<(), Self::Error>;
}

// Provider boundary for the verified savepoint algorithm. The Write
// contract requires rollback to preserve the mark until explicit release.
impl<S: Write> verified::Savepoints<Error<S::Error>> for S {
    type Mark = S::Mark;

    fn save(&mut self) -> Result<Self::Mark, S::Error> {
        self.savepoint().map_err(Error::Backend)
    }

    fn restore(&mut self, mark: Self::Mark) -> Result<(), S::Error> {
        self.rollback_to(mark).map_err(Error::Backend)
    }

    fn release_mark(&mut self, mark: Self::Mark) -> Result<(), S::Error> {
        self.release(mark).map_err(Error::Backend)
    }

    fn combine(operation: Error<S::Error>, cleanup: Error<S::Error>) -> Error<S::Error> {
        Error::Cleanup {
            operation: Box::new(operation),
            cleanup: Box::new(cleanup),
        }
    }
}

impl<S, T, F> verified::Attempt<S, T, Error<S::Error>> for F
where
    S: Write,
    F: FnOnce(&mut S) -> Result<T, S::Error>,
{
    fn run(self, store: &mut S) -> Result<T, S::Error> {
        self(store)
    }
}

/// Mutating tree operations never leave a half-split tree after an ordinary
/// storage or budget error. If cleanup fails, the provider must refuse further
/// use; both errors remain available to the SQL outcome mapper.
fn atomic<S: Write, T>(
    store: &mut S,
    f: impl FnOnce(&mut S) -> Result<T, S::Error>,
) -> Result<T, S::Error> {
    verified::atomic(store, f)
}

/// Byte ordering of table keys matches SQLite's signed 64-bit rowids.
pub fn rowid_key(value: i64) -> [u8; 8] {
    ((value as u64) ^ (1 << 63)).to_be_bytes()
}

pub fn decode_rowid<E>(key: &[u8]) -> Result<i64, E> {
    let bytes: [u8; 8] = key.try_into().map_err(|_| Error::Corrupt("rowid length"))?;
    Ok((u64::from_be_bytes(bytes) ^ (1 << 63)) as i64)
}
