//! Adapter contract. The facade tests use an in-memory implementation; production
//! delegates to the existing distributed coordinator, never a local engine txn.
use crate::{Outcome, Result, TransactionId, WriteOptions};
use sto_core::protocol::wire::{Bound, Row};

/// A revocable read boundary. The final copy releases its registration.
#[derive(Clone)]
pub enum PinnedSnapshot {
    Custom {
        boundary: sto_core::protocol::wire::ReadSnapshot,
        check: std::sync::Arc<dyn Fn() -> Result<()> + Send + Sync>,
    },
    #[cfg(feature = "rocksdb-engine")]
    Native(std::sync::Arc<mako_runtime::history::SnapshotLease>),
}

impl PinnedSnapshot {
    pub(crate) fn check_registration(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        match self {
            Self::Custom { boundary, check } => {
                check()?;
                Ok(*boundary)
            }
            #[cfg(feature = "rocksdb-engine")]
            Self::Native(lease) => {
                lease
                    .check_registration()
                    .map_err(crate::runtime::convert)?;
                Ok(lease.boundary())
            }
        }
    }

    pub fn check(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        match self {
            Self::Custom { .. } => self.check_registration(),
            #[cfg(feature = "rocksdb-engine")]
            Self::Native(lease) => {
                lease.check().map_err(crate::runtime::convert)?;
                Ok(lease.boundary())
            }
        }
    }
}

impl std::fmt::Debug for PinnedSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Custom { boundary, .. } => boundary.fmt(f),
            #[cfg(feature = "rocksdb-engine")]
            Self::Native(lease) => lease.boundary().fmt(f),
        }
    }
}

pub trait Backend: Send + Sync {
    #[cfg(feature = "rocksdb-engine")]
    fn set_promotion_limits(&self, _: crate::PromotionLimits) -> Result<()> {
        Err(crate::Error::unsupported(
            "replica promotion settings unavailable",
        ))
    }
    fn set_checkpoint_bytes(&self, _: u64, _: bool) -> Result<()> {
        Err(crate::Error::unsupported("persistent log unavailable"))
    }
    fn session_limits(&self) -> Result<crate::SessionLimits> {
        Err(crate::Error::unsupported("numbered sessions unavailable"))
    }
    fn set_session_limits(&self, _: crate::SessionLimits) -> Result<()> {
        Err(crate::Error::unsupported("numbered sessions unavailable"))
    }
    fn history(&self, _change: Option<crate::HistoryOptions>) -> Result<crate::HistoryStatus> {
        Err(crate::Error::unsupported("history unavailable"))
    }

    fn pin_snapshot(&self, at: Option<crate::MakoTimestamp>) -> Result<PinnedSnapshot> {
        if at.is_some() {
            return Err(crate::Error::unsupported(
                "caller-selected snapshot time unavailable",
            ));
        }
        Ok(PinnedSnapshot::Custom {
            boundary: self.snapshot()?,
            check: std::sync::Arc::new(|| Ok(())),
        })
    }

    fn replica_status(&self) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica status unavailable"))
    }
    fn check_authority(&self, _: std::time::Duration) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica authority unavailable"))
    }
    fn change_membership(
        &self,
        _: u64,
        _: u64,
        _: crate::MembershipChange,
        _: std::time::Duration,
    ) -> Result<crate::ReplicaStatus> {
        Err(crate::Error::unsupported("replica membership unavailable"))
    }
    /// Authority and recovery are ready. Occupied transaction lanes may still
    /// return Busy. A replicated follower can stay open while this is false.
    fn ready(&self) -> bool {
        true
    }
    /// Capture an HLC and routing generation without retaining a lane.
    /// A later read must recheck authority and reject a changed generation.
    fn snapshot(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        Err(crate::Error::unsupported("snapshots unavailable"))
    }
    fn property_int_value(&self, _name: &str) -> Result<Option<u64>> {
        Err(crate::Error::unsupported("storage properties unavailable"))
    }
    fn column_families(&self) -> Vec<(String, u64)>;
    fn validate_write(&self, options: &WriteOptions) -> Result<()>;
    /// An empty synchronous batch is a barrier for earlier writes.
    fn sync_wal(&self) -> Result<()> {
        Err(crate::Error::unsupported("journal barrier unavailable"))
    }
    /// Either return one exclusively owned attempt or fail without starting work.
    fn begin(&self) -> Result<Box<dyn Session>>;
    /// A current point read has no externally recoverable identity. Commit
    /// must certify all observations together, without saving a decision.
    /// The deadline covers the entire call, including any previous attempts.
    fn begin_read(&self, deadline: std::time::Instant) -> Result<Box<dyn Session>>;
    /// Allow a backend to avoid starting an unused write transaction.
    /// The caller still checks admission and binds this same lease before
    /// reading. Other backends can use an ordinary session.
    fn begin_snapshot(&self, _pin: &PinnedSnapshot) -> Result<Box<dyn Session>> {
        self.begin()
    }
    /// Resolve the saved decision and finish every participant before success.
    fn resolve(&self, id: TransactionId) -> Result<Outcome>;
}

/// Methods record read/range dependencies and see their own writes. Commit uses
/// global write-lock acquisition followed by read validation. Except for
/// `begin_read`, current transactions also require logged 2PC. A successful
/// synchronous commit must cover all preceding writes in the same journal.
/// Unconfirmed cleanup prevents stream reuse. Keep protection for uncertain
/// writes. A read that can no longer publish may release its coordinator hold.
pub trait Session: Send {
    /// Immutable term of the log permit captured at begin. Each effect and
    /// proposal must retain that fence. Backends without term fencing return None;
    /// the persistent local log uses its fixed term.
    fn authority(&self) -> Option<u64> {
        None
    }
    /// Keep the lease for the entire attempt, including an idle reader.
    fn bind_snapshot(&mut self, pin: &PinnedSnapshot) -> Result<()> {
        self.set_read_snapshot(pin.check_registration()?)
    }
    /// Select committed versions at or below this HLC. This mode rejects writes
    /// and finishes only through rollback. It does not record OCC dependencies.
    fn set_read_snapshot(&mut self, _: sto_core::protocol::wire::ReadSnapshot) -> Result<()> {
        Err(crate::Error::unsupported("snapshots unavailable"))
    }
    fn id(&self) -> TransactionId;
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()>;
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()>;
    /// Return at most limit rows, in the requested order. The facade asks for
    /// one extra row so truncation becomes an explicit error.
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>>;
    /// Return a bounded page in traversal order, or empty only at EOF. A
    /// nonempty short page is not EOF. Only used in read-only snapshot sessions.
    fn scan_page(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        self.scan(table, lower, upper, reverse, 64)
    }
    fn commit(self: Box<Self>) -> Result<()>;
    /// Backends which always commit synchronously can use this default.
    fn commit_with_sync(self: Box<Self>, _sync: bool) -> Result<()> {
        self.commit()
    }
    fn rollback(self: Box<Self>) -> Result<()>;
}
