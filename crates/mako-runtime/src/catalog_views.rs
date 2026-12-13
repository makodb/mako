//! Independently timed catalog views retained by one original participant.
use super::*;
use std::collections::BTreeMap;
use sto_core::protocol::catalog_view::{
    Descriptor, Operation, Reply, MAX_DESCRIPTOR_BYTES, MAX_VIEWS,
};
use sto_core::protocol::scope_set::Admission;
#[path = "catalog_alias_writers.rs"]
mod writers;
#[path = "catalog_alias_connections.rs"]
mod connections;
use writers::WriterRound;

#[derive(Default)]
pub(super) struct Views {
    slots: BTreeMap<u64, Slot>,
    highest: u64,
    bytes: usize,
    original: Option<Arc<dyn sto::OwnedReadViewBackend>>,
}
struct Slot {
    descriptor: Descriptor,
    log_id: u16,
    view: Arc<dyn sto::CatalogReadViewBackend>,
    reader: Arc<crate::writer_claims::Reader>,
    checked: bool,
    alias: Option<sto::CatalogAlias>,
    writer: Option<WriterRound>,
    exported: Option<sto_core::protocol::read_lease::Id>,
    connection: Option<Arc<crate::writer_claims::ConnectionClaim>>,
    exported_connection: Option<ConnectionLeaseId>,
}
impl Views {
    pub(super) fn connection_exports(&self) -> impl Iterator<Item = ConnectionLeaseId> + '_ {
        self.slots.values().filter_map(|slot| slot.exported_connection)
    }
    pub(super) fn exports(&self) -> impl Iterator<Item = (
        sto_core::protocol::read_lease::Id, &sto_core::protocol::write_reservations::Scope, u16, bool,
    )> {
        self.slots.values().filter_map(|slot| slot.exported.map(|id| (
            id, slot.descriptor.scope(), slot.log_id, slot.alias.as_ref().is_some_and(sto::CatalogAlias::is_writable),
        )))
    }
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
    pub(super) fn pending(&self) -> bool {
        self.slots.values().any(|slot| slot.alias.is_none()) || self.writers_pending()
    }
    pub(super) fn writers_pending(&self) -> bool {
        self.slots
            .values()
            .any(|slot| slot.writer.as_ref().is_some_and(WriterRound::pending))
    }
    pub(super) fn retain_original(&mut self, participant: &mut sto::Participant<'_>) -> Result<()> {
        if self.original.is_none() {
            self.original = Some(participant.export_read_view().map_err(engine)?);
        }
        Ok(())
    }
    pub(super) fn check(&self) -> Result<()> {
        if let Some(original) = &self.original {
            original.check_lifetime().map_err(engine)?;
        }
        for slot in self.slots.values() {
            slot.view.check_lifetime().map_err(engine)?;
        }
        Ok(())
    }
}
fn invalid() -> Error {
    Error::new(
        ErrorCode::Invalid,
        "catalog view changed its descriptor, authority or capture state",
    )
}
impl NativeEngine {
    // A capacity/publication refusal is recoverable only while the original
    // participant still owns its epoch. Generation changes alone are allowed.
    fn catalog_view_authority(&mut self, store: &Store) -> Result<()> {
        store.health()?;
        self.protection.as_ref().ok_or_else(invalid)?.check()?;
        self.catalog_views.check()?;
        // This is the original captured base, retained before any writes.
        // Its lifetime remains checkable after private effects; a fresh alias
        // cannot substitute its epoch for the original participant's authority.
        self.catalog_views
            .original
            .as_ref()
            .ok_or_else(invalid)?
            .check_lifetime()
            .map_err(engine)?;
        Ok(())
    }
    pub(super) fn catalog_view(
        &mut self,
        store: &Arc<Store>,
        owner: u32,
        identity: Identity,
        descriptor: &Descriptor,
        operation: &Operation,
    ) -> Result<Value> {
        if owner != store.owner
            || !self.captured_view
            || self.snapshot_only
            || !matches!(self.phase, Phase::Executing)
            || self.pending_extension.is_some()
        {
            return Err(invalid());
        }
        self.catalog_view_authority(store)?;
        let protection = self.protection.as_ref().ok_or_else(invalid)?.clone();
        let reader = self
            .reader_claim
            .as_ref()
            .and_then(|readers| readers.find(descriptor.scope()))
            .cloned()
            .ok_or_else(invalid)?;
        reader.check(&protection)?;
        let serial = descriptor.serial();
        let reader = self.catalog_views.slots.get(&serial)
            .map(|slot| slot.reader.clone()).unwrap_or(reader);
        reader.check(&protection)?;
        if self
            .catalog_views
            .slots
            .get(&serial)
            .is_some_and(|slot| slot.descriptor != *descriptor)
        {
            return Err(invalid());
        }
        let reply = match operation {
            Operation::ExportConnection | Operation::ExcludeConnections { .. } => {
                self.catalog_connection(store, descriptor, operation)?
            }
            Operation::StageWriter { .. }
            | Operation::CheckWriter { .. }
            | Operation::ConfirmWriter { .. }
            | Operation::CancelWriter { .. }
            | Operation::Mutate { .. } => self.catalog_writer(store, descriptor, operation)?,
            Operation::Capture => {
                if self.catalog_views.slots.contains_key(&serial) {
                    Reply::Admission(Admission::Admitted)
                } else {
                    if serial <= self.catalog_views.highest {
                        return Err(invalid());
                    }
                    self.catalog_views.highest = serial;
                    if self.catalog_views.slots.len() == MAX_VIEWS
                        || self.catalog_views.bytes.saturating_add(descriptor.bytes())
                            > MAX_DESCRIPTOR_BYTES
                    {
                        Reply::Admission(Admission::Capacity)
                    } else {
                        let table = store.table(TableKey {
                            table: descriptor.scope().table(),
                            warehouse: 0,
                        })?;
                        let (admission, reader) = store.writer_claims.try_capture_alias_reader(
                            self.writer_origin(), serial, descriptor.scope(), &protection,
                        )?;
                        match reader {
                            None => Reply::Admission(admission),
                            Some(reader) => match store
                                .database
                                .capture_catalog_read_view(&table.tree, descriptor.scope().prefix())
                            {
                            Ok(view) => {
                                view.check_lifetime().map_err(engine)?;
                                self.catalog_views.bytes += descriptor.bytes();
                                self.catalog_views.slots.insert(
                                    serial,
                                    Slot {
                                        descriptor: descriptor.clone(),
                                        log_id: table.log_id,
                                        view,
                                        reader,
                                        checked: false,
                                        alias: None,
                                        writer: None,
                                        exported: None,
                                        connection: None,
                                        exported_connection: None,
                                    },
                                );
                                Reply::Admission(Admission::Admitted)
                            }
                            Err(error) if error.kind == sto::ErrorKind::Capacity => {
                                Reply::Admission(Admission::Capacity)
                            }
                            Err(error) if error.kind == sto::ErrorKind::Conflict => {
                                Reply::Admission(Admission::Blocked)
                            }
                            Err(error) => return Err(engine(error)),
                            },
                        }
                    }
                }
            }
            Operation::Cancel => {
                if serial > self.catalog_views.highest {
                    return Err(invalid());
                }
                if self
                    .catalog_views
                    .slots
                    .get(&serial)
                    .is_some_and(|slot| slot.alias.is_some())
                {
                    return Err(invalid());
                }
                if let Some(slot) = self.catalog_views.slots.remove(&serial) {
                    self.catalog_views.bytes -= slot.descriptor.bytes();
                }
                Reply::Done
            }
            Operation::Check => {
                let slot = self
                    .catalog_views
                    .slots
                    .get_mut(&serial)
                    .ok_or_else(invalid)?;
                if slot.alias.is_some() {
                    return Err(invalid());
                }
                let facts = slot.view.read_view_facts().map_err(engine)?;
                if facts.captured_epoch != facts.current_epoch {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "catalog capture epoch changed",
                    ));
                }
                slot.checked = facts.is_current();
                Reply::Check(facts)
            }
            Operation::Confirm => {
                let slot = self
                    .catalog_views
                    .slots
                    .get_mut(&serial)
                    .ok_or_else(invalid)?;
                if !slot.checked {
                    return Err(invalid());
                }
                if slot.alias.is_none() {
                    // A refused capture must not consume the native frame's
                    // bounded alias slots. Bind only after all owners checked.
                    let mut participant = self.worker.resume_participant().map_err(engine)?;
                    let bound = participant
                        .bind_catalog_view(slot.view.clone())
                        .map_err(engine);
                    participant.retain();
                    slot.alias = Some(bound?);
                }
                Reply::Done
            }
            Operation::Snapshot => {
                let slot = self.catalog_views.slots.get(&serial).ok_or_else(invalid)?;
                if slot.alias.is_none() { return Err(invalid()); }
                let facts = slot.view.read_view_facts().map_err(engine)?;
                if facts.captured_epoch != facts.current_epoch {
                    return Err(Error::new(ErrorCode::Conflict, "catalog snapshot epoch changed"));
                }
                Reply::Snapshot {
                    incarnation: store.snapshot_incarnation,
                    epoch: facts.captured_epoch,
                    generation: facts.captured_generation,
                }
            }
            Operation::ExcludeReaders { source } => {
                if self.catalog_views.pending() { return Err(invalid()); }
                let slot = self.catalog_views.slots.get(&serial).ok_or_else(invalid)?;
                if !slot.alias.as_ref().is_some_and(sto::CatalogAlias::is_writable) {
                    return Err(invalid());
                }
                let origin = self.writer_origin();
                let held = self.writer_claims.iter_mut()
                    .find(|held| held.claim.scope == *descriptor.scope()).ok_or_else(invalid)?;
                // Borrow the source before taking Claims. A retained gate keeps
                // the exact source even when that completed lease later closes.
                let view = if held.exclusion.is_none() {
                    source.map(|id| store.read_views.get(id)).transpose()?
                } else { None };
                let source_reader = view.as_ref()
                    .map(|view| view.completed_reader(descriptor.scope())).transpose()?;
                let admission = store.writer_claims.exclude_alias(
                    held, origin, serial, (*source, source_reader.as_deref()), &protection,
                )?;
                Reply::ReaderExclusion(admission)
            }
            Operation::Export => {
                if self.catalog_views.pending() { return Err(invalid()); }
                let origin = self.writer_origin();
                let slot = self.catalog_views.slots.get_mut(&serial).ok_or_else(invalid)?;
                if slot.alias.is_none() { return Err(invalid()); }
                let exported = if let Some(id) = slot.exported {
                    store.read_views.renew(id)?;
                    id
                } else {
                    let id = store.read_views.export_catalog(slot.view.clone(), &protection, origin, reader.clone())?;
                    slot.exported = Some(id);
                    id
                };
                Reply::Exported(exported)
            }
            Operation::Get { access, key } => {
                let slot = self.catalog_views.slots.get(&serial).ok_or_else(invalid)?;
                let alias = slot.alias.as_ref().ok_or_else(invalid)?;
                reader.point(access, key)?;
                protection.point(access, key)?;
                let mut participant = self.worker.resume_participant().map_err(engine)?;
                let value = participant.catalog_get(alias, key).map_err(engine);
                participant.retain();
                let value = value?;
                if value
                    .value
                    .as_ref()
                    .is_some_and(|value| value.len() > MAX_VALUE)
                {
                    return Err(Error::new(
                        ErrorCode::Capacity,
                        "catalog value exceeds protocol limit",
                    ));
                }
                Reply::Point {
                    value: value.value,
                    commit_time: value.commit_time,
                }
            }
            Operation::ScanPage { access, request } => {
                let slot = self.catalog_views.slots.get(&serial).ok_or_else(invalid)?;
                let alias = slot.alias.as_ref().ok_or_else(invalid)?;
                let bounds = mako_sharding::full_scan_core::BoundRequest::decode(request)
                    .map_err(crate::storage::shard_error)?
                    .bounds;
                reader.range(
                    access,
                    &Bound::Included(bounds.lo),
                    &bounds.hi.map_or(Bound::Unbounded, Bound::Excluded),
                )?;
                let mut participant = self.worker.resume_participant().map_err(engine)?;
                let page = crate::scan::produce_catalog_alias(
                    store,
                    &protection,
                    (&mut participant, alias),
                    identity,
                    access,
                    request,
                );
                participant.retain();
                let Value::Page { bytes, .. } = page? else {
                    unreachable!("scan producer returns a page")
                };
                Reply::Page { bytes }
            }
        };
        reader.check(&protection)?;
        if let Some(slot) = self.catalog_views.slots.get(&serial) {
            slot.reader.check(&protection)?;
        }
        self.catalog_view_authority(store)?;
        let value = Value::CatalogView {
            view: descriptor.clone(),
            reply,
        };
        // Include the response envelope, including a large catalog prefix.
        encoded_size(&(0u32, identity, Ok::<_, Error>(&value)))?;
        Ok(value)
    }
}
