//! Alias observations and intents live in the original STO frame. Alias handles
//! contain only immutable view ownership and admission state, never a row ledger.
use super::*;
use crate::{distributed::Row, CatalogReadView};
use std::ops::Bound;
pub use sto_core::catalog::adoption::Admission as CatalogWriterAdmission;
use sto_core::catalog::adoption::{Stage, State as WriterState};

/// Local native admission only. Distributed callers must retain their original
/// claims and certify all owners before exposing writes. Refusal changes no
/// alias state or transaction observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogAdmission {
    Admitted,
    SnapshotChanged,
    WriterBusy,
}

/// Bound to one transaction frame. Clones share the same alias and view.
/// Binding the same physical capture again returns that transaction's alias.
#[derive(Clone)]
pub struct CatalogAlias(pub(super) Arc<AliasState>);
pub(super) struct AliasState {
    id: usize,
    view: CatalogReadView,
    writer: WriterState,
    scanned: AtomicBool,
}
impl CatalogAlias {
    pub fn table(&self) -> u64 {
        self.0.view.table()
    }
    pub fn prefix(&self) -> &[u8] {
        self.0.view.prefix()
    }
    pub fn is_writable(&self) -> bool {
        self.0.writable()
    }
    pub fn is_writer_pending(&self) -> bool {
        self.0.writer.is_pending()
    }
}
impl AliasState {
    pub(super) fn writable(&self) -> bool {
        self.writer.is_writable()
    }
    pub(super) fn reserves_scope(&self) -> bool {
        self.writer.reserves_scope()
    }
    pub(super) fn contains(&self, table: u64, key: &[u8]) -> bool {
        self.view.table() == table && key.starts_with(self.view.prefix())
    }
    pub(super) fn check_lifetime(&self) -> std::result::Result<(), CheckError> {
        self.view.check_lifetime().map_err(check_error)
    }
}
fn check_error(error: Error) -> CheckError {
    match error {
        Error::Conflict => Conflict::ReadValidation.into(),
        _ => sto_core::AdapterFault::invariant(sto_core::AdapterPhase::Validation).into(),
    }
}
impl Adapter {
    pub(super) fn validate_catalog_range(
        &self,
        observed: &Observation,
        locked: bool,
    ) -> std::result::Result<(), CheckError> {
        let alias = observed.catalog.as_ref().expect("catalog observation");
        alias.check_lifetime()?;
        if !alias.writable() {
            return Ok(());
        }
        let facts = alias.view.catalog_facts().map_err(check_error)?;
        if facts.captured != observed.version
            || facts.current != observed.version
            || (!locked && facts.writers != 0)
        {
            return Err(Conflict::PredicateValidation.into());
        }
        // Final validation has the canonical physical scanner lock, verified
        // through cx.guard by the caller. Own row reservations are then expected.
        Ok(())
    }
}
impl Transaction<'_> {
    fn catalog_state(&self, alias: &CatalogAlias) -> Result<Arc<AliasState>> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        if !self
            .catalogs
            .get(alias.0.id)
            .is_some_and(|bound| Arc::ptr_eq(&bound.0, &alias.0))
        {
            return Err(Error::InvalidState(
                "catalog alias belongs to another transaction",
            ));
        }
        alias.0.view.check_lifetime()?;
        if self.epoch != self.db.epoch.load(Ordering::Acquire) {
            return Err(Error::Conflict);
        }
        Ok(alias.0.clone())
    }

    /// Retain a caller-certified physical view in this transaction. Distinct
    /// captures remain independent even when their table and prefix match.
    pub fn bind_catalog_view(&mut self, view: CatalogReadView) -> Result<CatalogAlias> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        if !view.belongs_to(&self.db) {
            return Err(Error::InvalidState("foreign catalog view"));
        }
        view.check_lifetime()?;
        if view.base().captured_epoch() != self.epoch
            || (self.snapshot_read
                && (view.base().position().index > self.position.index
                    || view.base().captured_generation() > self.data_generation))
        {
            return Err(Error::Conflict);
        }
        if let Some(alias) = self
            .catalogs
            .iter()
            .find(|alias| Arc::ptr_eq(alias.0.view.base(), view.base()))
        {
            return Ok(alias.clone());
        }
        if self.catalogs.len() == crate::MAX_OWNED_READ_VIEWS {
            return Err(Error::TooLarge);
        }
        let alias = CatalogAlias(Arc::new(AliasState {
            id: self.catalogs.len(),
            view,
            writer: WriterState::default(),
            scanned: AtomicBool::new(false),
        }));
        self.catalogs.push(alias.clone());
        Ok(alias)
    }

    /// Activate native OCC for this alias without replacing any observation.
    /// This is local admission, not a distributed writer certificate.
    pub fn adopt_catalog_writer(&mut self, alias: &CatalogAlias) -> Result<CatalogAdmission> {
        let state = self.catalog_state(alias)?;
        if state.writable() {
            return Ok(CatalogAdmission::Admitted);
        }
        if state.writer.is_pending() {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let admission = self.catalog_admission(&state)?;
        if admission != CatalogAdmission::Admitted {
            return Ok(admission);
        }
        if state.scanned.load(Ordering::Acquire) {
            self.catalog_physical_range(true, false)?;
        }
        state.writer.activate().map_err(adoption_error)?;
        Ok(CatalogAdmission::Admitted)
    }
    fn catalog_admission(&mut self, state: &Arc<AliasState>) -> Result<CatalogAdmission> {
        // Snapshot readers skip certification against current versions. Neither
        // direct nor staged writer adoption may grant them a writable alias.
        self.require_writable()?;
        let overlaps = |other: &AliasState| {
            state.view.table() == other.view.table()
                && (state.view.prefix().starts_with(other.view.prefix())
                    || other.view.prefix().starts_with(state.view.prefix()))
        };
        if self
            .catalogs
            .iter()
            .any(|other| other.0.reserves_scope() && overlaps(&other.0))
        {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let mut legacy_write = false;
        self.core
            .visit_items(&self.db.resource, |item| {
                if let (Key::Row(table, key), Some(Intent::Row { .. })) = (item.key, item.intent) {
                    legacy_write |= state.contains(*table, key);
                }
            })
            .map_err(core)?;
        if legacy_write {
            return Ok(CatalogAdmission::WriterBusy);
        }
        let facts = state.view.catalog_facts()?;
        if facts.captured != facts.current {
            return Ok(CatalogAdmission::SnapshotChanged);
        }
        if facts.writers != 0 {
            return Ok(CatalogAdmission::WriterBusy);
        }
        Ok(CatalogAdmission::Admitted)
    }

    /// Tentative local admission. No writes or physical scanner reservations
    /// are created until confirmation. The caller must certify every owner.
    pub fn stage_catalog_writer(
        &mut self,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<CatalogWriterAdmission> {
        let state = self.catalog_state(alias)?;
        match state.writer.stage(attempt).map_err(adoption_error)? {
            Stage::Pending => return Ok(CatalogWriterAdmission::Pending),
            Stage::Writable => return Ok(CatalogWriterAdmission::AlreadyWritable),
            Stage::Fresh => (),
        }
        let admission = self.catalog_admission(&state)?;
        if admission != CatalogAdmission::Admitted {
            state.writer.refuse(attempt).map_err(adoption_error)?;
            return Ok(match admission {
                CatalogAdmission::SnapshotChanged => CatalogWriterAdmission::SnapshotChanged,
                CatalogAdmission::WriterBusy => CatalogWriterAdmission::WriterBusy,
                CatalogAdmission::Admitted => unreachable!(),
            });
        }
        self.core
            .with_item(&self.db.resource, Key::CatalogAdmission(state.id), |item| {
                if matches!(item.observation(), sto_core::ObservationRef::Unobserved) {
                    item.set_predicate(Observation {
                        version: 0,
                        epoch: self.epoch,
                        meta: None,
                        catalog: Some(state.clone()),
                        snapshot_read: false,
                    })?;
                    item.local_mut().epoch = self.epoch;
                }
                Ok(())
            })
            .map_err(core)?;
        state.writer.begin(attempt).map_err(adoption_error)?;
        Ok(CatalogWriterAdmission::Pending)
    }
    /// Confirmation cannot return a typed stale/busy refusal. After the first
    /// owner confirms, failures require cleanup of the original transaction.
    pub fn confirm_catalog_writer(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        let state = self.catalog_state(alias)?;
        state
            .writer
            .check_confirmation(attempt)
            .map_err(adoption_error)?;
        if state.scanned.load(Ordering::Acquire) {
            self.catalog_physical_range(true, false)?;
        }
        state.writer.confirm(attempt).map_err(adoption_error)
    }
    pub fn cancel_catalog_writer(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        self.catalog_state(alias)?
            .writer
            .cancel(attempt)
            .map_err(adoption_error)
    }

    /// The original frame owns one physical range item. Alias scans have their
    /// own scoped predicates, so this adds no global-generation observation.
    fn catalog_physical_range(&mut self, scan: bool, write: bool) -> Result<()> {
        self.core
            .with_item(&self.db.resource, Key::Range, |item| {
                if item.local().snapshot.is_none() {
                    *item.local_mut() = Local {
                        snapshot: Some(self.snapshot.clone()),
                        meta: None,
                        value: None,
                        version: self.data_generation,
                        epoch: self.epoch,
                        scan: false,
                        snapshot_read: false,
                    };
                }
                item.local_mut().scan |= scan;
                if write {
                    item.add_write(Intent::WriteRange)?;
                }
                Ok(())
            })
            .map_err(core)
    }

    fn catalog_row(&mut self, state: &Arc<AliasState>, key: &[u8]) -> Result<Key> {
        if key.len() > MAX_KEY_BYTES {
            return Err(Error::TooLarge);
        }
        if !state.contains(state.view.table(), key) {
            return Err(Error::InvalidState("key outside catalog alias"));
        }
        let logical = Key::CatalogRow(state.id, state.view.table(), key.to_vec());
        let loaded = self
            .core
            .with_item(&self.db.resource, logical.clone(), |item| {
                Ok(item.local().snapshot.is_some())
            })
            .map_err(core)?;
        if loaded {
            return Ok(logical);
        }
        let snapshot = state.view.base().snapshot().clone();
        let table = state.view.table();
        let value = snapshot.get(&data_key(table, key))?;
        if key.len().saturating_add(value.as_ref().map_or(0, Vec::len)) > MAX_COMMAND_BYTES {
            return Err(Error::TooLarge);
        }
        let version = optional_u64(
            snapshot.get(&version_key(table, key))?,
            "catalog row version",
        )?;
        if value.is_some() && version == 0 {
            return Err(Error::Corruption(
                "catalog row has no durable generation".into(),
            ));
        }
        // All aliases use the exact same physical KeyMeta and lock Arc.
        let meta = self.db.key_meta(&Key::Row(table, key.to_vec()))?;
        self.core
            .with_item(&self.db.resource, logical.clone(), |item| {
                item.add_read(Observation {
                    version,
                    epoch: self.epoch,
                    meta: Some(meta.clone()),
                    catalog: Some(state.clone()),
                    snapshot_read: false,
                })?;
                *item.local_mut() = Local {
                    snapshot: Some(snapshot),
                    meta: Some(meta),
                    value,
                    version,
                    epoch: self.epoch,
                    scan: false,
                    snapshot_read: false,
                };
                Ok(())
            })
            .map_err(core)?;
        Ok(logical)
    }

    /// Read this alias's immutable base plus its own core-owned private intent.
    /// The timestamp always describes the original base, including tombstones.
    pub fn catalog_get(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<Row> {
        let state = self.catalog_state(alias)?;
        let logical = self.catalog_row(&state, key)?;
        let value = self
            .core
            .with_item(&self.db.resource, logical, |item| {
                Ok(match item.intent() {
                    Some(Intent::Row { value, .. }) => value.clone(),
                    _ => item.local().value.clone(),
                })
            })
            .map_err(core)?;
        let commit_time = crate::distributed::decode_time(
            state
                .view
                .base()
                .snapshot()
                .get(&crate::distributed::time_key(state.view.table(), key))?,
        )?;
        state.view.check_lifetime()?;
        Ok(Row {
            table: state.view.table(),
            key: key.to_vec(),
            value,
            commit_time,
        })
    }

    pub fn catalog_put(&mut self, alias: &CatalogAlias, key: &[u8], value: &[u8]) -> Result<()> {
        self.require_writable()?;
        if key.len().saturating_add(value.len()) > MAX_COMMAND_BYTES {
            return Err(Error::TooLarge);
        }
        self.catalog_write(alias, key, Some(value.to_vec()))
    }
    pub fn catalog_delete(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<()> {
        self.require_writable()?;
        self.catalog_write(alias, key, None)
    }
    fn catalog_write(
        &mut self,
        alias: &CatalogAlias,
        key: &[u8],
        value: Option<Vec<u8>>,
    ) -> Result<()> {
        let state = self.catalog_state(alias)?;
        if !state.writable() {
            return Err(Error::InvalidState("catalog alias is read-only"));
        }
        let logical = self.catalog_row(&state, key)?;
        self.catalog_physical_range(false, true)?;
        self.core
            .with_item(&self.db.resource, logical, |item| {
                item.add_write(Intent::Row {
                    value,
                    generation: 0,
                })
            })
            .map_err(core)?;
        self.writes = true;
        Ok(())
    }

    fn catalog_range(&mut self, state: &Arc<AliasState>) -> Result<()> {
        if state.writable() {
            self.catalog_physical_range(true, false)?;
        }
        let generation = state.view.catalog_facts()?.captured;
        self.core
            .with_item(&self.db.resource, Key::CatalogRange(state.id), |item| {
                if !item.local().scan {
                    item.set_predicate(Observation {
                        version: generation,
                        epoch: self.epoch,
                        meta: None,
                        catalog: Some(state.clone()),
                        snapshot_read: false,
                    })?;
                    *item.local_mut() = Local {
                        snapshot: Some(state.view.base().snapshot().clone()),
                        meta: None,
                        value: None,
                        version: generation,
                        epoch: self.epoch,
                        scan: true,
                        snapshot_read: false,
                    };
                }
                Ok(())
            })
            .map_err(core)?;
        state.scanned.store(true, Ordering::Release);
        Ok(())
    }

    pub fn catalog_scan(
        &mut self,
        alias: &CatalogAlias,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        let state = self.catalog_state(alias)?;
        check_bounds(&state, lower, upper)?;
        if limit > crate::MAX_READ_VIEW_ROWS {
            return Err(Error::TooLarge);
        }
        self.catalog_range(&state)?;
        let (start, end) = normalized(lower, upper);
        if limit == 0 || end.as_ref().is_some_and(|end| *end <= start) {
            return Ok(Vec::new());
        }
        let mut staged = BTreeMap::new();
        if state.writable() && self.writes {
            self.core
                .visit_items(&self.db.resource, |item| {
                    if let (Key::CatalogRow(id, _, key), Some(Intent::Row { value, .. })) =
                        (item.key, item.intent)
                    {
                        if *id == state.id
                            && key >= &start
                            && end.as_ref().is_none_or(|end| key < end)
                        {
                            staged.insert(key.clone(), value.clone());
                        }
                    }
                })
                .map_err(core)?;
        }
        let table = state.view.table();
        let from = data_key(table, &start);
        let to = end.map(|end| data_key(table, &end)).unwrap_or_else(|| {
            if table == u64::MAX {
                vec![2]
            } else {
                data_key(table + 1, b"")
            }
        });
        let mut rows = BTreeMap::new();
        let mut bytes = 0usize;
        let mut too_large = false;
        state.view.base().snapshot().scan(
            &from,
            Some(&to),
            reverse,
            usize::MAX,
            &mut |key, value| {
                let key = &key[9..];
                if !staged.contains_key(key) {
                    bytes = bytes
                        .saturating_add(key.len())
                        .saturating_add(value.len())
                        .saturating_add(16);
                    if key.len() > MAX_KEY_BYTES || bytes > MAX_COMMAND_BYTES {
                        too_large = true;
                        return Ok(false);
                    }
                    rows.insert(key.to_vec(), (value.to_vec(), false));
                }
                Ok(rows.len() < limit)
            },
        )?;
        if too_large {
            return Err(Error::TooLarge);
        }
        for (key, value) in staged {
            if let Some(value) = value {
                rows.insert(key, (value, true));
            }
        }
        let ordered: Vec<_> = if reverse {
            rows.into_iter().rev().take(limit).collect()
        } else {
            rows.into_iter().take(limit).collect()
        };
        let mut rows = Vec::with_capacity(ordered.len());
        let mut bytes = 0usize;
        for (key, (value, private)) in ordered {
            bytes = bytes
                .saturating_add(key.len())
                .saturating_add(value.len())
                .saturating_add(16);
            if bytes > MAX_COMMAND_BYTES {
                return Err(Error::TooLarge);
            }
            if !private
                && optional_u64(
                    state
                        .view
                        .base()
                        .snapshot()
                        .get(&version_key(table, &key))?,
                    "catalog scan row version",
                )? == 0
            {
                return Err(Error::Corruption(
                    "catalog row has no durable generation".into(),
                ));
            }
            let commit_time = crate::distributed::decode_time(
                state
                    .view
                    .base()
                    .snapshot()
                    .get(&crate::distributed::time_key(table, &key))?,
            )?;
            rows.push(Row {
                table,
                key,
                value: Some(value),
                commit_time,
            });
        }
        state.view.check_lifetime()?;
        Ok(rows)
    }

    /// Include tombstones and rows omitted by a page limit in the original base.
    /// A containing range from this same alias can supply a conservative maximum.
    /// Every call still observes the scoped predicate and checks view lifetime.
    pub fn catalog_range_dependency(
        &mut self,
        alias: &CatalogAlias,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
    ) -> Result<MakoTimestamp> {
        let state = self.catalog_state(alias)?;
        check_bounds(&state, lower, upper)?;
        self.catalog_range(&state)?;
        let (start, end) = normalized(lower, upper);
        if end.as_ref().is_some_and(|end| *end <= start) {
            return Ok(MakoTimestamp::ZERO);
        }
        let table = state.view.table();
        if let Some(cached) = self.catalog_range_dependencies.get(&state.id) {
            if cached.covers(table, &start, end.as_deref()) {
                state.view.check_lifetime()?;
                return Ok(cached.timestamp);
            }
        }
        let lower = start.clone();
        let upper = end.clone();
        let start = crate::distributed::time_key(table, &start);
        let end = end
            .map(|end| crate::distributed::time_key(table, &end))
            .unwrap_or_else(|| {
                if table == u64::MAX {
                    vec![0, 10]
                } else {
                    crate::distributed::time_key(table + 1, b"")
                }
            });
        let mut dependency = MakoTimestamp::ZERO;
        let mut failure = None;
        #[cfg(test)]
        {
            self.range_dependency_scans += 1;
        }
        state.view.base().snapshot().scan(
            &start,
            Some(&end),
            false,
            usize::MAX,
            &mut |_, value| {
                match crate::distributed::decode_time(Some(value.to_vec())) {
                    Ok(time) => dependency = dependency.max(time.timestamp()),
                    Err(error) => {
                        failure = Some(error);
                        return Ok(false);
                    }
                }
                Ok(true)
            },
        )?;
        if let Some(error) = failure {
            return Err(error);
        }
        state.view.check_lifetime()?;
        self.catalog_range_dependencies.insert(
            state.id,
            RangeDependency {
                table,
                lower,
                upper,
                timestamp: dependency,
            },
        );
        Ok(dependency)
    }
}
fn adoption_error(error: sto_core::catalog::Error) -> Error {
    match error {
        sto_core::catalog::Error::Capacity => Error::TooLarge,
        _ => Error::InvalidState("catalog writer attempt changed"),
    }
}
impl Adapter {
    pub(super) fn validate_catalog_admission(
        &self,
        observed: &Observation,
        final_check: bool,
    ) -> std::result::Result<(), CheckError> {
        let alias = observed
            .catalog
            .as_ref()
            .expect("catalog admission observation");
        alias.check_lifetime()?;
        if observed.epoch != self.epoch.load(Ordering::Acquire)
            || (final_check && alias.writer.is_pending())
        {
            return Err(Conflict::PredicateValidation.into());
        }
        Ok(())
    }
}
fn check_bounds(state: &AliasState, lower: Bound<&[u8]>, upper: Bound<&[u8]>) -> Result<()> {
    let valid = |bound: Bound<&[u8]>| match bound {
        Bound::Included(key) | Bound::Excluded(key) => key.len() <= MAX_KEY_BYTES + 1,
        Bound::Unbounded => true,
    };
    if !valid(lower) || !valid(upper) {
        return Err(Error::TooLarge);
    }
    if !sto_core::catalog::contains_range(state.view.prefix(), lower, upper) {
        return Err(Error::InvalidState("range outside catalog alias"));
    }
    Ok(())
}
fn normalized(lower: Bound<&[u8]>, upper: Bound<&[u8]>) -> (Vec<u8>, Option<Vec<u8>>) {
    let after = |key: &[u8]| {
        let mut next = key.to_vec();
        next.push(0);
        next
    };
    let lower = match lower {
        Bound::Unbounded => Vec::new(),
        Bound::Included(key) => key.to_vec(),
        Bound::Excluded(key) => after(key),
    };
    let upper = match upper {
        Bound::Unbounded => None,
        Bound::Included(key) => Some(after(key)),
        Bound::Excluded(key) => Some(key.to_vec()),
    };
    (lower, upper)
}
