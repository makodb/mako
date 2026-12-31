use crate::{Error, Result};

/// Supported opening options. Other RocksDB tuning methods are intentionally absent.
#[derive(Clone, Debug)]
pub struct Options {
    pub(crate) history: crate::HistoryOptions,
    pub(crate) create: bool,
    pub(crate) error_if_exists: bool,
    pub(crate) masstree: bool,
    pub(crate) max_transactions: u32,
    pub(crate) replication: Option<crate::ReplicationOptions>,
    #[cfg(feature = "rocksdb-engine")]
    pub(crate) promotion: crate::PromotionLimits,
    pub(crate) checkpoint_bytes: Option<u64>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            history: Default::default(),
            create: false,
            error_if_exists: false,
            masstree: false,
            max_transactions: 4,
            replication: None,
            #[cfg(feature = "rocksdb-engine")]
            promotion: crate::PromotionLimits::default(),
            checkpoint_bytes: None,
        }
    }
}
impl Options {
    /// Configure this replica's limits at open. Either zero requires exact catch-up.
    #[cfg(feature = "rocksdb-engine")]
    pub fn set_promotion_limits(&mut self, limits: crate::PromotionLimits) {
        self.promotion = limits;
    }
    /// Checkpoint after this many applied journal bytes. Omit to retain the
    /// saved threshold. Defaults are 2 GiB locally and 256 MiB for Raft.
    /// An explicit threshold follows the database through its first add.
    pub fn set_checkpoint_bytes(&mut self, limit: u64) -> Result<()> {
        if limit == 0 { return Err(Error::invalid("checkpoint bytes must be positive")); }
        self.checkpoint_bytes = Some(limit);
        Ok(())
    }
    /// Run Raft inside the calling process. Replicated open returns before
    /// election; monitor replica_status and check_authority before serving.
    pub fn set_replication(&mut self, mut replication: crate::ReplicationOptions) -> Result<()> {
        replication.normalize()?;
        self.replication = Some(replication);
        Ok(())
    }
    /// The default is 300 seconds. KeepAll is different from Seconds(0).
    pub fn set_history_window(&mut self, window: crate::HistoryWindow) {
        self.history.window = Some(window);
    }
    /// An open read expires this many seconds after capture (default 600).
    pub fn set_max_snapshot_age_seconds(&mut self, seconds: u64) {
        self.history.max_snapshot_age_seconds = Some(seconds);
    }
    pub fn create_if_missing(&mut self, value: bool) {
        self.create = value;
    }
    pub fn set_error_if_exists(&mut self, value: bool) {
        self.error_if_exists = value;
    }
    /// Mako extension. Reopen the same durable image with or without Masstree.
    pub fn set_masstree(&mut self, value: bool) {
        self.masstree = value;
    }
    /// Mako extension. Concurrent transactions consume separate coordinator streams.
    pub fn set_max_transactions(&mut self, value: u32) {
        self.max_transactions = value;
    }
}

#[derive(Clone, Debug, Default)]
pub struct WriteOptions {
    pub(crate) sync: bool,
    pub(crate) disable_wal: bool,
}
impl WriteOptions {
    /// Force this transaction and all earlier writes to disk before success.
    /// The local default (false) writes the journal to the OS. A power loss
    /// can lose the newest writes. Replicated groups always force.
    pub fn set_sync(&mut self, value: bool) {
        self.sync = value;
    }
    pub fn disable_wal(&mut self, value: bool) {
        self.disable_wal = value;
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.disable_wal {
            return Err(Error::unsupported(
                "Mako transactions require the decision log",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct OptimisticTransactionOptions {
    snapshot: bool,
}
impl OptimisticTransactionOptions {
    pub fn set_snapshot(&mut self, value: bool) {
        self.snapshot = value;
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.snapshot {
            return Err(Error::unsupported(
                "transaction snapshots are not supported; use read-only db.snapshot()",
            ));
        }
        Ok(())
    }
}

/// Bytewise range bounds. Iterators include lower and exclude upper.
#[derive(Clone, Debug, Default)]
pub struct ReadOptions {
    pub(crate) snapshot: Option<std::sync::Arc<crate::snapshot::SnapshotToken>>,
    pub(crate) lower: Option<Vec<u8>>,
    pub(crate) upper: Option<Vec<u8>>,
}
impl ReadOptions {
    pub fn set_snapshot(&mut self, snapshot: &crate::SnapshotWithThreadMode<'_, crate::DB>) {
        self.snapshot = Some(snapshot.token.clone());
    }

    pub fn set_iterate_lower_bound<K: Into<Vec<u8>>>(&mut self, key: K) {
        self.lower = Some(key.into());
    }
    pub fn set_iterate_upper_bound<K: Into<Vec<u8>>>(&mut self, key: K) {
        self.upper = Some(key.into());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Forward,
    Reverse,
}
#[derive(Clone, Copy, Debug)]
pub enum IteratorMode<'a> {
    Start,
    End,
    From(&'a [u8], Direction),
}
