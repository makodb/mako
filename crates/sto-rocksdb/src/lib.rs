//! Direct RocksDB datatype for local Rust STO, with decided Raft redo application.
//! Native I/O is deliberately outside the bounded datatype callbacks. Committed
//! values exist only in RocksDB and transaction-local native snapshot leases.
#![deny(unsafe_code)]
mod checkpoint;
mod command;
mod creation_core;
mod database;
mod directory;
mod disk_usage;
mod layout;
mod replication;
pub use directory::{control_path, Placement};
#[cfg(feature = "s3-sim")]
pub use directory::{import_rebuilt_s3, DirtyGeneration};
pub use layout::META as METADATA_COLUMN_FAMILY;
#[cfg(feature = "s3-sim")]
pub use mako_rocksdb_store::Simulator;
pub mod distributed;
pub mod recovery;
mod transaction;

pub use checkpoint::Checkpoint;
pub use command::{
    ApplyOutcome, Command, CommandBody, Mutation, Outcome, OutcomeKind, Position, RequestId,
    MAX_COMMAND_BYTES, MAX_KEY_BYTES, MAX_OPERATIONS, MAX_REPLICATED_BYTES,
};
#[cfg(feature = "test-hooks")]
pub use database::ApplyFault;
pub use database::{Database, Table};
pub use disk_usage::{DiskUsage, FileSystemUsage};
#[cfg(feature = "test-hooks")]
pub use mako_rocksdb_store::adoption_crash_point;
pub use mako_rocksdb_store::{BlockLayout, FileRetention};
pub use replication::replication_frames;
pub use sto_core::clock::{distributed::CommitTime, MakoTimestamp};
pub use transaction::{Prepared, ReadSnapshot, Transaction, Worker};

pub type Result<T, E = Error> = std::result::Result<T, E>;
#[derive(Debug)]
pub enum Error {
    Storage(String),
    Busy(String),
    Corruption(String),
    Core(String),
    Conflict,
    /// A first-time write would go behind (or tie) the locked row head.
    StaleCommitTime,
    SnapshotTooOld {
        requested: MakoTimestamp,
        cutoff: MakoTimestamp,
    },
    Fenced,
    WrongGroup,
    UnknownTable(u64),
    AlreadyExists,
    TooLarge,
    VersionExhausted,
    InvalidCommand(&'static str),
    RequestReuse,
    AppliedGap {
        expected: u64,
        received: u64,
    },
    InvalidState(&'static str),
}
impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<mako_rocksdb_store::BlobError> for Error {
    fn from(error: mako_rocksdb_store::BlobError) -> Self {
        if error.is_corruption() {
            Self::Corruption(error.0)
        } else if error.is_busy() {
            Self::Busy(error.0)
        } else {
            Self::Storage(error.0)
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::InvalidData => Self::Corruption(error.to_string()),
            std::io::ErrorKind::WouldBlock => Self::Busy(error.to_string()),
            _ => Self::Storage(error.to_string()),
        }
    }
}
impl Error {
    /// Missing metadata of an already selected generation is permanent.
    fn required(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::NotFound {
            Self::Corruption(error.to_string())
        } else {
            error.into()
        }
    }
}
pub(crate) fn core(error: impl std::fmt::Display) -> Error {
    Error::Core(error.to_string())
}
pub(crate) fn mutex<T>(lock: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub mod history;
mod history_core;
mod row;
