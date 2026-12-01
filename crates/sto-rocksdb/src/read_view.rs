//! Immutable base views independent of an affine STO participant's lifetime.
use crate::database::{data_key, optional_u64, required_u64, table_key, version_key};
use crate::distributed::{decode_time, time_key, Row};
use crate::layout::Snapshot;
use crate::{Database, Error, Position, Result, MAX_COMMAND_BYTES, MAX_KEY_BYTES};
use std::ops::Bound;
use std::sync::{atomic::Ordering, Arc};

/// Per-database distinct exported snapshots. Clones share one reservation.
/// Runtime leases must impose their own admission, renewal and release policy.
pub const MAX_OWNED_READ_VIEWS: usize = 128;
pub const MAX_READ_VIEW_ROWS: usize = 4096;

impl Database {
    /// Capture an independent physical base without starting a transaction or
    /// changing any participant's snapshot. The caller must certify the view
    /// across owners before exposing distributed data.
    pub fn capture_read_view(self: &Arc<Self>) -> Result<Arc<OwnedReadView>> {
        self.ensure_distributed()?;
        let (snapshot, position, epoch) = self.snapshot()?;
        let generation = required_u64(
            snapshot.get(crate::database::GENERATION)?,
            "snapshot generation",
        )?;
        let view = OwnedReadView::new(self.clone(), snapshot, position, epoch, generation)?;
        view.check_lifetime()?;
        Ok(view)
    }
}

/// Keeps the native snapshot and its database root alive after transaction and
/// worker completion. Reads neither refresh the snapshot nor register new OCC
/// dependencies. Callers must certify the distributed cut before using data and
/// retain routing/decision authority separately. This is not a new transaction.
pub struct OwnedReadView {
    db: Arc<Database>,
    snapshot: Arc<Snapshot>,
    position: Position,
    epoch: u64,
    generation: u64,
}

impl OwnedReadView {
    pub(crate) fn snapshot(&self) -> &Arc<Snapshot> {
        &self.snapshot
    }
    pub(crate) fn new(
        db: Arc<Database>,
        snapshot: Arc<Snapshot>,
        position: Position,
        epoch: u64,
        generation: u64,
    ) -> Result<Arc<Self>> {
        db.owned_read_views
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_OWNED_READ_VIEWS).then_some(count + 1)
            })
            .map_err(|_| Error::TooLarge)?;
        Ok(Arc::new(Self {
            db,
            snapshot,
            position,
            epoch,
            generation,
        }))
    }

    pub fn position(&self) -> Position {
        self.position
    }
    pub fn captured_generation(&self) -> u64 {
        self.generation
    }
    pub fn captured_epoch(&self) -> u64 {
        self.epoch
    }

    /// Ordinary commits may advance data without invalidating this immutable
    /// view. Storage replacement and poisoned owners must instead refuse it.
    pub fn check_lifetime(&self) -> Result<()> {
        self.db.ensure_serving()?;
        if self.db.runtime.health() != sto_core::RuntimeHealth::Healthy {
            return Err(Error::Fenced);
        }
        if self.db.epoch.load(Ordering::Acquire) != self.epoch {
            return Err(Error::Conflict);
        }
        self.db.ensure_serving()
    }

    /// Observe distributed publication and writer facts without replacing this snapshot.
    /// The caller must retain distributed completion and routing authority.
    pub fn read_view_facts(&self) -> Result<crate::ReadViewFacts> {
        self.read_view_facts_inner(|| {})
    }

    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn read_view_facts_after_reservations(
        &self,
        after_reservations: impl FnOnce(),
    ) -> Result<crate::ReadViewFacts> {
        self.read_view_facts_inner(after_reservations)
    }

    fn read_view_facts_inner(
        &self,
        after_reservations: impl FnOnce(),
    ) -> Result<crate::ReadViewFacts> {
        self.db.ensure_distributed()?;
        self.check_lifetime()?;
        // Sample reservations first, so a writer finishing during observation
        // cannot hide both its reservation and its new publication generation.
        let writers = self.db.range.writer_reservations();
        after_reservations();
        let current_generation = self.db.range.generation.load(Ordering::Acquire);
        let current_epoch = self.db.epoch.load(Ordering::Acquire);
        self.check_lifetime()?;
        Ok(crate::ReadViewFacts {
            captured_generation: self.generation,
            current_generation,
            captured_epoch: self.epoch,
            current_epoch,
            writers,
        })
    }

    fn check_table(&self, table: u64) -> Result<()> {
        self.check_lifetime()?;
        if self.snapshot.get(&table_key(table))?.is_none() {
            return Err(Error::UnknownTable(table));
        }
        Ok(())
    }

    fn row(&self, table: u64, key: Vec<u8>, value: Option<Vec<u8>>) -> Result<Row> {
        let version = optional_u64(
            self.snapshot.get(&version_key(table, &key))?,
            "snapshot version",
        )?;
        if value.is_some() && version == 0 {
            return Err(Error::Corruption(
                "live row has no durable generation".into(),
            ));
        }
        let commit_time = decode_time(self.snapshot.get(&time_key(table, &key))?)?;
        Ok(Row {
            table,
            key,
            value,
            commit_time,
        })
    }

    /// Point reads include the captured logical time of tombstones/absence.
    pub fn get(&self, table: u64, key: &[u8]) -> Result<Row> {
        self.check_table(table)?;
        if key.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        let value = self.snapshot.get(&data_key(table, key))?;
        if key.len().saturating_add(value.as_ref().map_or(0, Vec::len)) > MAX_COMMAND_BYTES {
            return Err(Error::TooLarge);
        }
        let row = self.row(table, key.to_vec(), value)?;
        self.check_lifetime()?;
        Ok(row)
    }

    /// Bounded rows in the captured order. Returned timestamps
    /// describe only these rows, not a validation dependency for the range.
    pub fn scan(
        &self,
        table: u64,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.check_table(table)?;
        let valid = |bound: Bound<&[u8]>| match bound {
            Bound::Included(key) | Bound::Excluded(key) => key.len() <= MAX_KEY_BYTES,
            Bound::Unbounded => true,
        };
        if !valid(lower) || !valid(upper) || limit > MAX_READ_VIEW_ROWS {
            return Err(Error::TooLarge);
        }
        let from = match lower {
            Bound::Unbounded => data_key(table, b""),
            Bound::Included(key) => data_key(table, key),
            Bound::Excluded(key) => {
                let mut key = data_key(table, key);
                key.push(0);
                key
            }
        };
        let to = match upper {
            Bound::Unbounded if table == u64::MAX => vec![2],
            Bound::Unbounded => data_key(table + 1, b""),
            Bound::Excluded(key) => data_key(table, key),
            Bound::Included(key) => {
                let mut key = data_key(table, key);
                key.push(0);
                key
            }
        };
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        let mut too_large = false;
        self.snapshot
            .scan(&from, Some(&to), reverse, limit, &mut |key, value| {
                let key = &key[9..];
                bytes = bytes
                    .saturating_add(key.len())
                    .saturating_add(value.len())
                    .saturating_add(16);
                if key.len() > MAX_KEY_BYTES || bytes > MAX_COMMAND_BYTES {
                    too_large = true;
                    return Ok(false);
                }
                rows.push((key.to_vec(), value.to_vec()));
                Ok(true)
            })?;
        if too_large {
            return Err(Error::TooLarge);
        }
        let rows = rows
            .into_iter()
            .map(|(key, value)| self.row(table, key, Some(value)))
            .collect::<Result<Vec<_>>>()?;
        self.check_lifetime()?;
        Ok(rows)
    }
}

impl Drop for OwnedReadView {
    fn drop(&mut self) {
        self.db.owned_read_views.fetch_sub(1, Ordering::AcqRel);
    }
}
