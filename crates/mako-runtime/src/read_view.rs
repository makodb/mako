//! Immutable physical snapshots with original routing authority and finite leases.
use crate::{
    storage::{engine, Protection, Store},
    wire::*,
};
use mako_storage_api as sto;
use parking_lot::Mutex;
use std::{sync::Arc, time::Instant};
use sto_core::protocol::{
    journal::Outcome,
    read_lease::{Id, Origin, Registry, MAX_READ_LEASES},
};

pub(crate) const LEASE_MILLIS: u64 = 30_000;

// The exported reader guard checks the exact logical table and prefix before
// dispatch. The native catalog view itself fixes the physical table and prefix.
struct CatalogBase(Arc<dyn sto::CatalogReadViewBackend>);
impl sto::OwnedReadViewBackend for CatalogBase {
    fn check_lifetime(&self) -> sto::Result<()> { self.0.check_lifetime() }
    fn read_view_facts(&self) -> sto::Result<ReadViewCheck> {
        let catalog = self.0.catalog_facts()?;
        let physical = self.0.read_view_facts()?;
        self.0.check_lifetime()?;
        Ok(ReadViewCheck {
            captured_generation: catalog.captured,
            current_generation: catalog.current,
            captured_epoch: physical.captured_epoch,
            current_epoch: physical.current_epoch,
            writers: catalog.writers,
        })
    }
    fn get(&self, _table: &sto::Table, key: &[u8]) -> sto::Result<sto::VersionedValue> {
        self.0.get(key)
    }
    fn scan(
        &self, _table: &sto::Table, lower: std::ops::Bound<&[u8]>,
        upper: std::ops::Bound<&[u8]>, reverse: bool, limit: usize,
    ) -> sto::Result<Vec<sto::VersionedRow>> {
        self.0.scan(lower, upper, reverse, limit)
    }
}

pub(crate) struct View {
    pub native: Arc<dyn sto::OwnedReadViewBackend>,
    pub protection: Protection,
    // Set only by the original participant after confirmed physical completion.
    own_mutations: Mutex<Option<u64>>,
    // The same Arc is retained by the participant and every borrowed View.
    reader: Option<crate::writer_claims::Readers>,
}

impl View {
    pub(crate) fn completed_reader(
        &self,
        scope: &sto_core::protocol::write_reservations::Scope,
    ) -> Result<Arc<crate::writer_claims::Reader>> {
        self.protection.check()?;
        self.native.check_lifetime().map_err(engine)?;
        if self.own_mutations.lock().is_none() {
            return Err(Error::new(
                ErrorCode::Unknown,
                "reader source completion is unconfirmed",
            ));
        }
        let reader = self
            .reader
            .as_ref()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "reader source has no SQL scope"))?;
        let reader = reader.find(scope).ok_or_else(|| Error::new(ErrorCode::Invalid, "reader source scope changed"))?;
        reader.check(&self.protection)?;
        Ok(reader.clone())
    }
}

pub(crate) fn process(store: &Store, request: ReadViewRequest) -> ReadViewResponse {
    let result = (|| {
        if request.id.owner != store.owner || !request.action.valid() {
            return Err(Error::new(ErrorCode::Invalid, "invalid read-view request"));
        }
        let value = match request.action {
            ReadViewAction::Close => {
                store.read_views.close(request.id)?;
                ReadViewValue::Done
            }
            ReadViewAction::Renew => {
                store.read_views.renew(request.id)?;
                ReadViewValue::Done
            }
            action => {
                let view = store.read_views.get(request.id)?;
                let value = match action {
                    ReadViewAction::Check => ReadViewValue::Done,
                    ReadViewAction::CheckSuccessor => {
                        let own_mutations = (*view.own_mutations.lock()).ok_or_else(|| {
                            Error::new(
                                ErrorCode::Unknown,
                                "source publication count is unconfirmed",
                            )
                        })?;
                        let check = view.native.read_view_facts().map_err(engine)?;
                        ReadViewValue::Successor {
                            check,
                            own_mutations,
                        }
                    }
                    ReadViewAction::Get { access, key } => {
                        if let Some(reader) = &view.reader {
                            reader.point(&access, &key)?;
                        }
                        view.protection.point(&access, &key)?;
                        let table = store.table(access.table)?;
                        let row = view.native.get(&table.tree, &key).map_err(engine)?;
                        if row
                            .value
                            .as_ref()
                            .is_some_and(|value| value.len() > MAX_VALUE)
                        {
                            return Err(Error::new(
                                ErrorCode::Capacity,
                                "read-view row exceeds RPC value limit",
                            ));
                        }
                        ReadViewValue::Point {
                            value: row.value,
                            commit_time: row.commit_time,
                        }
                    }
                    ReadViewAction::Scan {
                        access,
                        lower,
                        upper,
                        reverse,
                        limit,
                    } => {
                        if let Some(reader) = &view.reader {
                            reader.range(&access, &lower, &upper)?;
                        }
                        view.protection.range(&access, &lower, &upper)?;
                        let table = store.table(access.table)?;
                        let rows = view
                            .native
                            .scan(&table.tree, lower.as_ref(), upper.as_ref(), reverse, limit)
                            .map_err(engine)?
                            .into_iter()
                            .map(|row| {
                                if row.key.len() > MAX_KEY || row.value.len() > MAX_VALUE {
                                    return Err(Error::new(
                                        ErrorCode::Capacity,
                                        "read-view row exceeds RPC limits",
                                    ));
                                }
                                Ok(Row {
                                    key: row.key,
                                    value: row.value,
                                    commit_time: row.commit_time,
                                })
                            })
                            .collect::<Result<Vec<_>>>()?;
                        ReadViewValue::Rows(rows)
                    }
                    _ => unreachable!("close and renewal handled before reading"),
                };
                view.protection.check()?;
                view.native.check_lifetime().map_err(engine)?;
                if let Some(reader) = &view.reader {
                    reader.check(&view.protection)?;
                }
                value
            }
        };
        if encoded_size(&value)? > MAX_BYTES - 256 {
            return Err(Error::new(
                ErrorCode::Capacity,
                "read-view response exceeds RPC limit",
            ));
        }
        Ok(value)
    })();
    ReadViewResponse {
        id: request.id,
        result,
    }
}

pub(crate) struct Views {
    started: Instant,
    registry: Mutex<Registry<Arc<View>>>,
    #[cfg(test)]
    offset: std::sync::atomic::AtomicU64,
}

impl Views {
    pub(crate) fn new(owner: u32) -> Result<Self> {
        Ok(Self {
            started: Instant::now(),
            registry: Mutex::new(Registry::new(
                owner,
                crate::receiver::fresh_lease()?,
                MAX_READ_LEASES,
            )?),
            #[cfg(test)]
            offset: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Sample ticks only after locking: a caller queued behind a newer sample
    /// must not present its earlier timestamp as a clock regression.
    fn with<T>(&self, f: impl FnOnce(&mut Registry<Arc<View>>, u64) -> Result<T>) -> Result<T> {
        let mut registry = self.registry.lock();
        let now = u64::try_from(self.started.elapsed().as_millis())
            .map_err(|_| Error::new(ErrorCode::Capacity, "read-view clock exhausted"))?;
        #[cfg(test)]
        let now = now
            .checked_add(self.offset.load(std::sync::atomic::Ordering::Acquire))
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "test read-view clock exhausted"))?;
        f(&mut registry, now)
    }

    pub(crate) fn export(
        &self,
        participant: &mut sto::Participant<'_>,
        protection: &Protection,
        origin: Origin,
        reader: Option<crate::writer_claims::Readers>,
    ) -> Result<Id> {
        protection.check()?;
        let native = participant.export_read_view().map_err(engine)?;
        self.reserve(native, protection, origin, reader)
    }

    pub(crate) fn export_catalog(
        &self,
        native: Arc<dyn sto::CatalogReadViewBackend>,
        protection: &Protection,
        origin: Origin,
        reader: Arc<crate::writer_claims::Reader>,
    ) -> Result<Id> {
        self.reserve(Arc::new(CatalogBase(native)), protection, origin,
            Some(crate::writer_claims::Readers::single(reader)))
    }

    fn reserve(
        &self, native: Arc<dyn sto::OwnedReadViewBackend>, protection: &Protection,
        origin: Origin, reader: Option<crate::writer_claims::Readers>,
    ) -> Result<Id> {
        let payload = Arc::new(View {
            native,
            protection: protection.clone(),
            own_mutations: Mutex::new(None),
            reader,
        });
        self.with(|registry, now| {
            payload.protection.check()?;
            payload.native.check_lifetime().map_err(engine)?;
            if let Some(reader) = &payload.reader {
                reader.check(&payload.protection)?;
            }
            registry.reserve(origin, payload, now, LEASE_MILLIS)
        })
    }

    /// Losing a lease does not change an already completed transaction's outcome.
    /// The client must check the assembled view after all terminal acknowledgments.
    pub(crate) fn complete(
        &self,
        id: Id,
        origin: Origin,
        outcome: Outcome,
        own_mutations: u64,
    ) -> Result<()> {
        if outcome == Outcome::Abort && own_mutations != 0 {
            return Err(Error::new(
                ErrorCode::Invalid,
                "aborted source cannot publish rows",
            ));
        }
        self.with(|registry, now| {
            registry.complete(id, origin, outcome, now, true)?;
            let view = registry.get(id, now, true)?;
            let mut saved = view.own_mutations.lock();
            if saved.is_some_and(|count| count != own_mutations) {
                return Err(Error::new(
                    ErrorCode::Conflict,
                    "source publication count changed",
                ));
            }
            *saved = Some(own_mutations);
            Ok(())
        })
    }

    pub(crate) fn get(&self, id: Id) -> Result<Arc<View>> {
        let view = self.with(|registry, now| registry.get(id, now, true).cloned())?;
        view.protection.check()?;
        view.native.check_lifetime().map_err(engine)?;
        if let Some(reader) = &view.reader {
            reader.check(&view.protection)?;
        }
        Ok(view)
    }

    pub(crate) fn renew(&self, id: Id) -> Result<()> {
        self.with(|registry, now| {
            registry.renew_with(id, now, LEASE_MILLIS, |view| {
                view.protection.check()?;
                if let Some(reader) = &view.reader {
                    reader.check(&view.protection)?;
                }
                view.native.check_lifetime().map_err(engine)
            })
        })
    }

    pub(crate) fn close(&self, id: Id) -> Result<()> {
        self.with(|registry, now| registry.close(id, now).map(|_| ()))
    }

    pub(crate) fn sweep(&self) -> Result<()> {
        self.with(|registry, now| registry.sweep(now).map(|_| ()))
    }

    pub(crate) fn clear(&self) {
        self.registry.lock().clear();
    }
}

#[cfg(all(test, feature = "rocksdb-engine"))]
#[path = "read_view_tests.rs"]
mod tests;
