//! Alias metadata, observations and range predicates in the original STO frame.
//! Writes remain canonical native Row items; this resource never stages writes
//! or emits locks, preserving the row adapter's injective direct-lock contract.
use super::*;
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, Ordering};
pub use sto_core::catalog::adoption::Admission as CatalogWriterAdmission;
use sto_core::catalog::adoption::{Stage, State as WriterState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogAdmission {
    Admitted,
    SnapshotChanged,
    WriterBusy,
}

#[derive(Clone)]
pub struct CatalogAlias(Arc<State>);
struct State {
    id: usize,
    table: ObjectId,
    pin: rows::CatalogPin,
    cut: rows::ReadCut,
    writer: WriterState,
}
impl CatalogAlias {
    pub fn prefix(&self) -> &[u8] {
        self.0.pin.prefix()
    }
    pub fn is_writable(&self) -> bool {
        self.0.writer.is_writable()
    }
    pub fn is_writer_pending(&self) -> bool {
        self.0.writer.is_pending()
    }
    /// Admission-state preflights for wrappers that must reject malformed
    /// attempts before entering a retained participant's fallible operation.
    /// These grant no authority; Table checks frame identity and state again.
    pub fn check_writer_stage(&self, attempt: u64) -> Result<(), AccessError> {
        self.0
            .writer
            .stage(attempt)
            .map(|_| ())
            .map_err(adoption_error)
    }
    pub fn check_writer_confirmation(&self, attempt: u64) -> Result<(), AccessError> {
        self.0
            .writer
            .check_confirmation(attempt)
            .map_err(adoption_error)
    }
    pub fn check_writer_cancellation(&self, attempt: u64) -> Result<(), AccessError> {
        self.0
            .writer
            .check_cancellation(attempt)
            .map_err(adoption_error)
    }
}
impl State {
    fn lifetime(&self) -> Result<(), NativeError> {
        self.cut.facts()?;
        self.pin.facts()?;
        Ok(())
    }
    fn writable(&self) -> bool {
        self.writer.is_writable()
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(super) enum Key {
    Bindings,
    Point(usize, Arc<[u8]>),
    Range(usize),
    Admission(usize),
}
pub(super) struct Local {
    bindings: Vec<CatalogAlias>,
    value: Option<VersionedRead>,
}
#[derive(Clone)]
enum Dependency {
    Row(rows::RowToken, u64),
    Absent(masstree::WorkerLease),
    Range,
    Admission,
}
#[derive(Clone)]
pub(super) struct Observation {
    state: Arc<State>,
    dependency: Dependency,
}
impl OpacityToken for Observation {
    fn observation_order(&self) -> ObservationOrder {
        ObservationOrder::Unordered
    }
}
pub(super) enum Intent {}
pub(super) struct Adapter {
    rows: rows::Rows,
    // Raw tables that have never bound an alias keep their original write path.
    // SQL tables consult a bounded metadata item, never a scan of the row set.
    used: AtomicBool,
}
impl Adapter {
    pub(super) fn new(rows: rows::Rows) -> Self {
        Self {
            rows,
            used: AtomicBool::new(false),
        }
    }
    fn check(
        &self,
        key: &Key,
        observation: &Observation,
        owner: Option<OwnerId>,
    ) -> Result<(), CheckError> {
        let state = &observation.state;
        state.lifetime().map_err(check_error)?;
        if matches!(observation.dependency, Dependency::Admission) {
            if owner.is_some() && state.writer.is_pending() {
                return Err(Conflict::PredicateValidation.into());
            }
            return Ok(());
        }
        if !state.writable() {
            return Ok(());
        }
        match &observation.dependency {
            Dependency::Admission => unreachable!("admission checked above"),
            Dependency::Row(token, version) => self
                .rows
                .borrow(*token)
                .and_then(|row| row.check(*version, owner.map(OwnerId::get)))
                .map_err(check_error),
            Dependency::Absent(worker) => {
                let Key::Point(_, key) = key else {
                    return Err(fault(AdapterPhase::Validation).into());
                };
                self.rows
                    .check_absence(worker, key, owner.map(OwnerId::get))
                    .map_err(check_error)
            }
            Dependency::Range => {
                let facts = match owner {
                    Some(owner) => state
                        .pin
                        .facts_for_owner(owner.get())
                        .map_err(check_error)?,
                    None => sto_core::catalog::OwnerFacts {
                        publication: state.pin.facts().map_err(check_error)?,
                        owned_writers: 0,
                    },
                };
                if facts.publication.captured != facts.publication.current
                    || facts.publication.writers != facts.owned_writers
                {
                    return Err(Conflict::PredicateValidation.into());
                }
                Ok(())
            }
        }
    }
}
fn check_error(error: NativeError) -> CheckError {
    match error {
        NativeError::Native(NativeStatus::Busy) => Conflict::ReadValidation.into(),
        _ => fault(AdapterPhase::Validation).into(),
    }
}
impl TObject for Adapter {
    type Key = Key;
    type Local = Local;
    type Observation = Observation;
    type Predicate = Observation;
    type Intent = Intent;
    type Prepared = ();
    fn new_local(&self, _: &Key) -> Result<Local, ItemInitError> {
        Ok(Local {
            bindings: Vec::new(),
            value: None,
        })
    }
    fn lock(
        &self,
        _: &Key,
        _: PreflightItem<'_, Self>,
        _: &mut LockContext<'_>,
    ) -> Result<(), PrepareError> {
        Ok(())
    }
    fn revalidate_read(
        &self,
        key: &Key,
        o: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> Result<(), CheckError> {
        self.check(key, o, None)
    }
    fn revalidate_predicate(
        &self,
        key: &Key,
        o: &Observation,
        _: &ExecutionCheckContext<'_>,
    ) -> Result<ObservationOrder, CheckError> {
        self.check(key, o, None)?;
        Ok(ObservationOrder::Unordered)
    }
    fn check_predicate(
        &self,
        key: &Key,
        o: &Observation,
        _: &(),
        cx: &PredicateContext<'_>,
    ) -> Result<Observation, CheckError> {
        self.check(key, o, Some(cx.owner()))?;
        Ok(o.clone())
    }
    fn check(
        &self,
        key: &Key,
        o: &Observation,
        _: &(),
        cx: &ValidationContext<'_>,
    ) -> Result<(), CheckError> {
        self.check(key, o, Some(cx.owner()))
    }
    fn install(
        &self,
        _: &Key,
        item: InstallItem<'_, Self>,
        _: &mut (),
        _: &mut InstallContext<'_>,
    ) {
        match *item.intent() {}
    }
    fn cleanup(
        &self,
        _: &Key,
        _: CleanupItem<'_, Self>,
        _: Option<&mut ()>,
        _: CleanupDisposition,
        _: &mut CleanupContext<'_>,
    ) {
    }
}

impl Table {
    /// Bind a caller-certified physical view to this exact STO frame. The
    /// catalog marker must precede its physical cut; distributed certification
    /// and routing authority remain the caller's responsibility.
    pub fn bind_catalog_view(
        &self,
        txn: &mut Transaction<'_, Active>,
        pin: rows::CatalogPin,
        cut: rows::ReadCut,
    ) -> Result<CatalogAlias, AccessError> {
        let rows = &self.resource.adapter().rows;
        if !pin.belongs_to(rows) {
            return Err(InvalidUse::WrongRuntime.into());
        }
        rows.check_cut(&cut).map_err(access)?;
        pin.facts().map_err(access)?;
        self.catalog.adapter().used.store(true, Ordering::Release);
        txn.with_item(&self.catalog, Key::Bindings, |entry| {
            let bindings = &mut entry.local_mut().bindings;
            if bindings.len() == sto_core::catalog::MAX_PINS {
                return Err(CapacityError::ItemLimit.into());
            }
            let alias = CatalogAlias(Arc::new(State {
                id: bindings.len(),
                table: self.object_id(),
                pin,
                cut,
                writer: WriterState::default(),
            }));
            bindings.push(alias.clone());
            Ok(alias)
        })
    }
    fn catalog_state(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
    ) -> Result<Arc<State>, AccessError> {
        if alias.0.table != self.object_id() {
            return Err(InvalidUse::WrongRuntime.into());
        }
        let bound = txn.with_item(&self.catalog, Key::Bindings, |entry| {
            Ok(entry
                .local()
                .bindings
                .get(alias.0.id)
                .is_some_and(|own| Arc::ptr_eq(&own.0, &alias.0)))
        })?;
        if !bound {
            return Err(InvalidUse::IllegalItemState.into());
        }
        alias.0.lifetime().map_err(access)?;
        Ok(alias.0.clone())
    }
    pub fn adopt_catalog_writer(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
    ) -> Result<CatalogAdmission, AccessError> {
        let state = self.catalog_state(txn, alias)?;
        if state.writable() {
            return Ok(CatalogAdmission::Admitted);
        }
        if state.writer.is_pending() {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let admission = self.catalog_admission(txn, &state)?;
        if admission == CatalogAdmission::Admitted {
            state.writer.activate().map_err(adoption_error)?;
        }
        Ok(admission)
    }
    fn catalog_admission(
        &self,
        txn: &mut Transaction<'_, Active>,
        state: &Arc<State>,
    ) -> Result<CatalogAdmission, AccessError> {
        let overlap = txn.with_item(&self.catalog, Key::Bindings, |entry| {
            Ok(entry.local().bindings.iter().any(|other| {
                other.0.writer.reserves_scope()
                    && (state.pin.prefix().starts_with(other.prefix())
                        || other.prefix().starts_with(state.pin.prefix()))
            }))
        })?;
        if overlap {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let mut legacy = false;
        txn.visit_items(&self.resource, |item| {
            if let (super::Key::Row(token), Some(_)) = (item.key, item.intent) {
                legacy |= self
                    .resource
                    .adapter()
                    .rows
                    .borrow(*token)
                    .expect("core row token")
                    .key()
                    .starts_with(state.pin.prefix());
            }
        })?;
        if legacy {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let facts = state.pin.facts().map_err(access)?;
        if facts.captured != facts.current {
            return Ok(CatalogAdmission::SnapshotChanged);
        }
        if facts.writers != 0 {
            return Ok(CatalogAdmission::WriterBusy);
        }
        Ok(CatalogAdmission::Admitted)
    }
    /// Stage local admission without activating row checks or allowing writes.
    /// The original frame cannot finish until this exact attempt is resolved.
    pub fn stage_catalog_writer(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<CatalogWriterAdmission, AccessError> {
        let state = self.catalog_state(txn, alias)?;
        match state.writer.stage(attempt).map_err(adoption_error)? {
            Stage::Pending => return Ok(CatalogWriterAdmission::Pending),
            Stage::Writable => return Ok(CatalogWriterAdmission::AlreadyWritable),
            Stage::Fresh => (),
        }
        let admission = self.catalog_admission(txn, &state)?;
        if admission != CatalogAdmission::Admitted {
            state.writer.refuse(attempt).map_err(adoption_error)?;
            return Ok(match admission {
                CatalogAdmission::SnapshotChanged => CatalogWriterAdmission::SnapshotChanged,
                CatalogAdmission::WriterBusy => CatalogWriterAdmission::WriterBusy,
                CatalogAdmission::Admitted => unreachable!(),
            });
        }
        txn.with_item(&self.catalog, Key::Admission(state.id), |entry| {
            if matches!(entry.observation(), ObservationRef::Unobserved) {
                entry.set_predicate(Observation {
                    state: state.clone(),
                    dependency: Dependency::Admission,
                })?;
            }
            Ok(())
        })?;
        state.writer.begin(attempt).map_err(adoption_error)?;
        Ok(CatalogWriterAdmission::Pending)
    }
    /// Confirmation is final local activation. Subsequent failure requires
    /// original-transaction cleanup, not cancellation of selected owners.
    pub fn confirm_catalog_writer(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<(), AccessError> {
        self.catalog_state(txn, alias)?
            .writer
            .confirm(attempt)
            .map_err(adoption_error)
    }
    pub fn cancel_catalog_writer(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<(), AccessError> {
        self.catalog_state(txn, alias)?
            .writer
            .cancel(attempt)
            .map_err(adoption_error)
    }
    pub(super) fn check_legacy_catalog_write(
        &self,
        txn: &mut Transaction<'_, Active>,
        key: &[u8],
    ) -> Result<(), AccessError> {
        if !self.catalog.adapter().used.load(Ordering::Acquire) {
            return Ok(());
        }
        let overlap =
            txn.with_item(&self.catalog, Key::Bindings, |entry| {
                Ok(entry.local().bindings.iter().any(|alias| {
                    alias.0.writer.reserves_scope() && key.starts_with(alias.prefix())
                }))
            })?;
        if overlap {
            return Err(InvalidUse::IllegalItemState.into());
        }
        Ok(())
    }
    fn catalog_point(
        &self,
        txn: &mut Transaction<'_, Active>,
        alias: &CatalogAlias,
        key: &[u8],
    ) -> Result<Arc<State>, AccessError> {
        if key.len() > sto_core::limits::MAX_KEY {
            return Err(CapacityError::KeyLimit.into());
        }
        let state = self.catalog_state(txn, alias)?;
        if !key.starts_with(state.pin.prefix()) {
            return Err(InvalidUse::IllegalItemState.into());
        }
        Ok(state)
    }
    pub fn catalog_get(
        &self,
        txn: &mut Transaction<'_, Active>,
        worker: &Worker,
        alias: &CatalogAlias,
        key: &[u8],
    ) -> Result<VersionedRead, AccessError> {
        let state = self.catalog_point(txn, alias, key)?;
        let mut result = txn.with_item(
            &self.catalog,
            Key::Point(state.id, Arc::from(key)),
            |entry| {
                if let Some(value) = &entry.local().value {
                    return Ok(value.clone());
                }
                let point = self
                    .resource
                    .adapter()
                    .rows
                    .locate_read_at(worker, key, &state.cut)
                    .map_err(access)?;
                let snapshot = point.read.map_err(access)?;
                let dependency = match (&point.location, &snapshot) {
                    (rows::Located::Row(token), Some(read)) => {
                        Dependency::Row(*token, read.version)
                    }
                    (rows::Located::Missing(..), None) => Dependency::Absent(worker.lease()),
                    _ => return Err(fault(AdapterPhase::Execute).into()),
                };
                let read = snapshot.map(selected).unwrap_or(VersionedRead {
                    value: None,
                    metadata: None,
                });
                let observation = Observation {
                    state: state.clone(),
                    dependency,
                };
                // Absence needs the commit owner when this frame inserts later.
                entry.set_predicate(observation)?;
                entry.local_mut().value = Some(read.clone());
                Ok(read)
            },
        )?;
        if state.writable() {
            // Canonical intents supply the private value. Dependency time
            // continues to describe the immutable base, even after a write.
            result.value = self.get_at(txn, worker, key, &state.cut)?.value;
        }
        state.lifetime().map_err(access)?;
        Ok(result)
    }
    /// Stage a canonical native Row intent using this alias's original base.
    /// A None value is a tombstone, including for originally absent keys.
    pub fn catalog_write(
        &self,
        txn: &mut Transaction<'_, Active>,
        worker: &Worker,
        alias: &CatalogAlias,
        key: &[u8],
        value: Option<&[u8]>,
    ) -> Result<VersionedRead, AccessError> {
        if value.is_some_and(|value| value.len() > sto_core::limits::MAX_VALUE) {
            return Err(CapacityError::BufferLimit.into());
        }
        let state = self.catalog_point(txn, alias, key)?;
        if !state.writable() {
            return Err(InvalidUse::IllegalItemState.into());
        }
        let prior = self.catalog_get(txn, worker, alias, key)?;
        let value = rows::Value::new(value).map_err(access)?;
        self.with_mutation_row_authorized(txn, worker, key, |row, entry| {
            if matches!(entry.observation(), ObservationRef::Unobserved) {
                self.resource
                    .adapter()
                    .read_with(entry, || row.read_at(&state.cut).map_err(access))?;
            }
            entry.add_write(super::Intent {
                value,
                source: None,
            })
        })?;
        state.lifetime().map_err(access)?;
        Ok(prior)
    }
    pub fn catalog_scan(
        &self,
        txn: &mut Transaction<'_, Active>,
        worker: &Worker,
        alias: &CatalogAlias,
        request: ScanRequest<'_>,
    ) -> Result<VersionedScan, AccessError> {
        let state = self.catalog_state(txn, alias)?;
        check_request(&state, request)?;
        txn.with_item(&self.catalog, Key::Range(state.id), |entry| {
            if matches!(entry.observation(), ObservationRef::Unobserved) {
                entry.set_predicate(Observation {
                    state: state.clone(),
                    dependency: Dependency::Range,
                })?;
            }
            Ok(())
        })?;
        let mut result = VersionedScan {
            rows: Vec::new(),
            dependency: None,
        };
        if request.limit == 0 || empty(request) {
            return Ok(result);
        }
        let mut staged = BTreeMap::new();
        if state.writable() {
            for row in self.intents(txn)? {
                if in_range(&row.key, request) {
                    staged.insert(row.key, row.value);
                }
            }
        }
        let mut after: Option<rows::Row> = None;
        let mut walked = 0usize;
        let mut bytes = 0usize;
        for _ in 0..self.config.max_scan_chunks {
            let mut page = masstree::ScanRequest::new(request.direction)
                .with_lower(request.lower)
                .with_upper(request.upper)
                .with_entry_capacity(self.config.scan_chunk_records)
                .with_key_arena_capacity(self.config.scan_max_key_arena_bytes);
            if let Some(row) = &after {
                page = match request.direction {
                    ScanDirection::Forward => page.with_lower(ScanBound::Excluded(row.key())),
                    ScanDirection::Reverse => page.with_upper(ScanBound::Excluded(row.key())),
                };
            }
            let chunk = self
                .resource
                .adapter()
                .rows
                .scan(worker, page)
                .map_err(access)?;
            if chunk.entries.is_empty() && !chunk.end {
                return Err(CapacityError::BufferLimit.into());
            }
            after = chunk.entries.last().cloned();
            for row in chunk.entries {
                walked += 1;
                if walked > self.config.max_scan_physical_records {
                    return Err(CapacityError::BufferLimit.into());
                }
                let read = selected(row.read_at(&state.cut).map_err(access)?);
                if let Some(time) = read.metadata {
                    result.dependency = Some(
                        result
                            .dependency
                            .map_or(time.timestamp(), |prior| prior.max(time.timestamp())),
                    );
                }
                let value = staged.remove(row.key()).unwrap_or(read.value);
                if result.rows.len() < request.limit {
                    if let Some(value) = value {
                        bytes = bytes
                            .saturating_add(row.key().len())
                            .saturating_add(value.len())
                            .saturating_add(16);
                        if bytes > sto_core::limits::MAX_MESSAGE_BYTES {
                            return Err(CapacityError::BufferLimit.into());
                        }
                        result.rows.push(VersionedScanRecord {
                            key: row.key().to_vec(),
                            value,
                            metadata: read.metadata,
                        });
                    }
                }
            }
            if chunk.end {
                if !staged.is_empty() {
                    return Err(fault(AdapterPhase::Execute).into());
                }
                state.lifetime().map_err(access)?;
                return Ok(result);
            }
        }
        Err(CapacityError::BufferLimit.into())
    }
}
fn adoption_error(error: sto_core::catalog::Error) -> AccessError {
    match error {
        sto_core::catalog::Error::Capacity => CapacityError::VersionExhausted.into(),
        _ => InvalidUse::IllegalItemState.into(),
    }
}
fn bound(bound: ScanBound<'_>) -> Bound<&[u8]> {
    match bound {
        ScanBound::Unbounded => Bound::Unbounded,
        ScanBound::Included(key) => Bound::Included(key),
        ScanBound::Excluded(key) => Bound::Excluded(key),
    }
}
fn check_request(state: &State, request: ScanRequest<'_>) -> Result<(), AccessError> {
    for bound in [request.lower, request.upper] {
        if let ScanBound::Included(key) | ScanBound::Excluded(key) = bound {
            if key.len() > sto_core::limits::MAX_KEY + 1 {
                return Err(CapacityError::KeyLimit.into());
            }
        }
    }
    if request.limit > 4096 {
        return Err(CapacityError::BufferLimit.into());
    }
    if !sto_core::catalog::contains_range(
        state.pin.prefix(),
        bound(request.lower),
        bound(request.upper),
    ) {
        return Err(InvalidUse::IllegalItemState.into());
    }
    Ok(())
}
fn in_range(key: &[u8], request: ScanRequest<'_>) -> bool {
    let lower = match request.lower {
        ScanBound::Unbounded => true,
        ScanBound::Included(lo) => key >= lo,
        ScanBound::Excluded(lo) => key > lo,
    };
    let upper = match request.upper {
        ScanBound::Unbounded => true,
        ScanBound::Included(hi) => key <= hi,
        ScanBound::Excluded(hi) => key < hi,
    };
    lower && upper
}
fn empty(request: ScanRequest<'_>) -> bool {
    match (request.lower, request.upper) {
        (ScanBound::Unbounded, _) | (_, ScanBound::Unbounded) => false,
        (ScanBound::Included(lo), ScanBound::Included(hi)) => lo > hi,
        (
            ScanBound::Included(lo) | ScanBound::Excluded(lo),
            ScanBound::Included(hi) | ScanBound::Excluded(hi),
        ) => lo >= hi,
    }
}
