//! Catalog publication markers share native row-lock and batch ownership.
use crate::transaction::Key;
use crate::{Database, Error, Result};
use mako_rocksdb_store::Blobs;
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
