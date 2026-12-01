//! Catalog publication markers share native row-lock and batch ownership.
use crate::transaction::Key;
use crate::{Database, Error, Result};
use mako_rocksdb_store::Blobs;
use std::ops::Bound;
use std::sync::{atomic::Ordering, Arc};
use sto_core::catalog::{BatchError, Facts};

const _: () = assert!(crate::MAX_OPERATIONS <= sto_core::catalog::MAX_BATCH_ROWS);

pub(crate) fn registry_error(error: sto_core::catalog::Error) -> Error {
    match error {
        sto_core::catalog::Error::Capacity => Error::TooLarge,
        sto_core::catalog::Error::Invalid => Error::InvalidState("catalog publication ownership"),
        sto_core::catalog::Error::Fenced => Error::Fenced,
    }
}
pub(crate) fn batch_error(error: BatchError<Error>) -> Error {
    match error {
        BatchError::Registry(error) => registry_error(error),
        BatchError::Apply(error) => error,
    }
}
pub(crate) fn acquire_error(error: sto_core::catalog::Error) -> sto_core::AcquireError {
    match error {
        sto_core::catalog::Error::Capacity => sto_core::CapacityError::BufferLimit.into(),
        _ => sto_core::AdapterFault::invariant(sto_core::AdapterPhase::Acquire).into(),
    }
}

/// Exact table/prefix publication facts, with the database's captured epoch.
/// Register this before capturing a physical view and certify it afterward.
/// It does not retain row data or replace native row/range dependencies.
#[derive(Clone)]
pub struct CatalogPin {
    db: Arc<Database>,
    epoch: u64,
    pin: sto_core::catalog::Pin,
}
impl Database {
    /// Called with apply_gate held. Reuse the validated native plan and keep
    /// row, range and catalog metadata behind the same atomic publication.
    pub(crate) fn publish_rows<R>(
        &self,
        published: &[(Key, u64)],
        data_generation: Option<u64>,
        apply: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        self.catalogs
            .publish_atomic(
                published,
                |(key, _)| {
                    let Key::Row(table, key) = key else {
                        unreachable!("row publication plan")
                    };
                    (*table, key.as_slice())
                },
                || {
                    let result = apply()?;
                    let metadata = crate::mutex(&self.metadata);
                    for (key, generation) in published {
                        if let Some(meta) = metadata.get(key).and_then(std::sync::Weak::upgrade) {
                            meta.generation.store(*generation, Ordering::Release);
                        }
                    }
                    if let Some(generation) = data_generation {
                        self.range.generation.store(generation, Ordering::Release);
                    }
                    Ok(result)
                },
            )
            .map_err(batch_error)
    }
    pub fn capture_catalog_pin(self: &Arc<Self>, table: u64, prefix: &[u8]) -> Result<CatalogPin> {
        let _gate = crate::mutex(&self.apply_gate);
        self.ensure_serving()?;
        if self.runtime.health() != sto_core::RuntimeHealth::Healthy {
            return Err(Error::Fenced);
        }
        if self
            .rocks()
            .get(&crate::database::table_key(table))?
            .is_none()
        {
            return Err(Error::UnknownTable(table));
        }
        Ok(CatalogPin {
            db: self.clone(),
            epoch: self.epoch.load(Ordering::Acquire),
            pin: self
                .catalogs
                .capture(table, prefix)
                .map_err(registry_error)?,
        })
    }
}
impl CatalogPin {
    pub fn table(&self) -> u64 {
        self.pin.table()
    }
    pub fn prefix(&self) -> &[u8] {
        self.pin.prefix()
    }
    pub fn belongs_to(&self, db: &Arc<Database>) -> bool {
        Arc::ptr_eq(&self.db, db)
    }
    pub fn facts(&self) -> Result<Facts> {
        let _gate = crate::mutex(&self.db.apply_gate);
        self.db.ensure_serving()?;
        if self.db.runtime.health() != sto_core::RuntimeHealth::Healthy {
            return Err(Error::Fenced);
        }
        if self.db.epoch.load(Ordering::Acquire) != self.epoch {
            return Err(Error::Conflict);
        }
        self.pin.facts().map_err(registry_error)
    }
}

/// Immutable physical data and publication facts for one exact table/prefix.
/// Reads enforce this scope and never change it or register STO dependencies.
/// Certification across owners and any writer adoption remain the caller's job.
#[derive(Clone)]
pub struct CatalogReadView {
    pin: CatalogPin,
    base: Arc<crate::OwnedReadView>,
}
impl Database {
    pub fn capture_catalog_read_view(
        self: &Arc<Self>,
        table: u64,
        prefix: &[u8],
    ) -> Result<CatalogReadView> {
        // Register before the physical capture, so publication in between is
        // visible to certification. A failed capture releases both reservations.
        let pin = self.capture_catalog_pin(table, prefix)?;
        let base = self.capture_read_view()?;
        let view = CatalogReadView { pin, base };
        view.check_lifetime()?;
        Ok(view)
    }
}
impl CatalogReadView {
    pub(crate) fn base(&self) -> &Arc<crate::OwnedReadView> {
        &self.base
    }
    pub fn table(&self) -> u64 {
        self.pin.table()
    }
    pub fn prefix(&self) -> &[u8] {
        self.pin.prefix()
    }
    pub fn belongs_to(&self, db: &Arc<Database>) -> bool {
        self.pin.belongs_to(db)
    }
    pub fn check_lifetime(&self) -> Result<()> {
        self.catalog_facts().map(|_| ())
    }
    /// Old data remains readable after publication; only a current marker can
    /// be considered for writer adoption, which also requires native OCC.
    pub fn catalog_facts(&self) -> Result<Facts> {
        self.base.check_lifetime()?;
        self.pin.facts()
    }
    /// Global facts remain available for the existing distributed-cut protocol.
    pub fn read_view_facts(&self) -> Result<crate::ReadViewFacts> {
        self.check_lifetime()?;
        self.base.read_view_facts()
    }
    pub fn get(&self, key: &[u8]) -> Result<crate::distributed::Row> {
        self.check_lifetime()?;
        if !key.starts_with(self.prefix()) {
            return Err(Error::InvalidState("key outside catalog view"));
        }
        let row = self.base.get(self.table(), key)?;
        self.check_lifetime()?;
        Ok(row)
    }
    pub fn scan(
        &self,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<crate::distributed::Row>> {
        self.check_lifetime()?;
        if !sto_core::catalog::contains_range(self.prefix(), lower, upper) {
            return Err(Error::InvalidState("range outside catalog view"));
        }
        let rows = self.base.scan(self.table(), lower, upper, reverse, limit)?;
        self.check_lifetime()?;
        Ok(rows)
    }
}
