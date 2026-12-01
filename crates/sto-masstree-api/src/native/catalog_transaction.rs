use super::*;

/// An alias belongs to one retained participant. Clones retain the same native
/// view and core binding; they do not create another transaction or write set.
#[derive(Clone)]
pub struct CatalogAlias(Arc<Binding>);
struct Binding {
    id: usize,
    view: CatalogReadView,
    native: sto_masstree::CatalogAlias,
}
impl CatalogAlias {
    pub fn table(&self) -> &Table {
        self.0.view.table()
    }
    pub fn prefix(&self) -> &[u8] {
        self.0.view.prefix()
    }
    pub fn is_writable(&self) -> bool {
        self.0.native.is_writable()
    }
    pub fn is_writer_pending(&self) -> bool {
        self.0.native.is_writer_pending()
    }
}
impl Participant<'_> {
    pub fn bind_catalog_view(&mut self, view: CatalogReadView) -> Result<CatalogAlias> {
        self.worker.phase(ParticipantPhase::Collecting)?;
        if self.worker.protocol.sealed.is_some() {
            return Err(invalid("read view is sealed"));
        }
        if !view.belongs_to(&self.worker.database) {
            return Err(invalid("foreign catalog view"));
        }
        view.check_lifetime()?;
        if let Some(alias) = self
            .worker
            .protocol
            .catalogs
            .iter()
            .find(|alias| Arc::ptr_eq(alias.0.view.base(), view.base()))
        {
            return Ok(alias.clone());
        }
        if self.worker.protocol.catalogs.len() == sto_core::catalog::MAX_PINS {
            return Err(error(ErrorKind::Capacity, "catalog alias limit"));
        }
        let native = self.worker.participant(|txn, _| {
            view.table()
                .inner
                .bind_catalog_view(txn, view.pin(), view.base().cut().clone())
        })?;
        let alias = CatalogAlias(Arc::new(Binding {
            id: self.worker.protocol.catalogs.len(),
            view,
            native,
        }));
        self.worker.protocol.catalogs.push(alias.clone());
        Ok(alias)
    }
    fn alias(&self, alias: &CatalogAlias) -> Result<Arc<Binding>> {
        if self.worker.protocol.sealed.is_some() {
            return Err(invalid("read view is sealed"));
        }
        if !self
            .worker
            .protocol
            .catalogs
            .get(alias.0.id)
            .is_some_and(|own| Arc::ptr_eq(&own.0, &alias.0))
        {
            return Err(invalid("catalog alias belongs to another participant"));
        }
        alias.0.view.check_lifetime()?;
        Ok(alias.0.clone())
    }
    fn alias_point(&self, alias: &CatalogAlias, key: &[u8]) -> Result<Arc<Binding>> {
        let alias = self.alias(alias)?;
        if key.len() > sto_core::limits::MAX_KEY {
            return Err(error(ErrorKind::Capacity, "catalog key limit"));
        }
        if !key.starts_with(alias.view.prefix()) {
            return Err(invalid("key outside catalog alias"));
        }
        Ok(alias)
    }
    /// Local native admission only. The distributed coordinator must retain
    /// original claims and certify all owners before exposing alias writes.
    pub fn adopt_catalog_writer(&mut self, alias: &CatalogAlias) -> Result<CatalogAdmission> {
        self.worker.phase(ParticipantPhase::Collecting)?;
        let alias = self.alias(alias)?;
        self.worker.participant(|txn, _| {
            alias
                .view
                .table()
                .inner
                .adopt_catalog_writer(txn, &alias.native)
        })
    }
    pub fn stage_catalog_writer(
        &mut self,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<CatalogWriterAdmission> {
        self.worker.phase(ParticipantPhase::Collecting)?;
        let alias = self.alias(alias)?;
        alias.native.check_writer_stage(attempt).map_err(access)?;
        self.worker.participant(|txn, _| {
            alias
                .view
                .table()
                .inner
                .stage_catalog_writer(txn, &alias.native, attempt)
        })
    }
    pub fn confirm_catalog_writer(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        self.worker.phase(ParticipantPhase::Collecting)?;
        let alias = self.alias(alias)?;
        alias
            .native
            .check_writer_confirmation(attempt)
            .map_err(access)?;
        self.worker.participant(|txn, _| {
            alias
                .view
                .table()
                .inner
                .confirm_catalog_writer(txn, &alias.native, attempt)
        })
    }
    pub fn cancel_catalog_writer(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        self.worker.phase(ParticipantPhase::Collecting)?;
        let alias = self.alias(alias)?;
        alias
            .native
            .check_writer_cancellation(attempt)
            .map_err(access)?;
        self.worker.participant(|txn, _| {
            alias
                .view
                .table()
                .inner
                .cancel_catalog_writer(txn, &alias.native, attempt)
        })
    }
    pub(super) fn check_legacy_catalog_write(&self, table: &Table, key: &[u8]) -> Result<()> {
        if self.worker.protocol.catalogs.iter().any(|alias| {
            (alias.is_writable() || alias.is_writer_pending())
                && alias.table().inner.object_id() == table.inner.object_id()
                && key.starts_with(alias.prefix())
        }) {
            return Err(invalid("ordinary write overlaps a writable catalog alias"));
        }
        Ok(())
    }
    pub fn catalog_get(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<VersionedValue> {
        let alias = self.alias_point(alias, key)?;
        let read = self.worker.participant(|txn, worker| {
            alias
                .view
                .table()
                .inner
                .catalog_get(txn, worker, &alias.native, key)
        })?;
        self.worker.protocol.observe(read.metadata);
        Ok(VersionedValue {
            value: read.value.map(|value| value.as_ref().to_vec()),
            commit_time: read.metadata.unwrap_or_default(),
        })
    }
    pub fn catalog_mutate(
        &mut self,
        alias: &CatalogAlias,
        id: u16,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
        lock_now: bool,
    ) -> Result<bool> {
        let alias = self.alias_point(alias, key)?;
        if !alias.native.is_writable() {
            return Err(invalid("catalog alias is read-only"));
        }
        if value.len() > sto_core::limits::MAX_VALUE {
            return Err(error(ErrorKind::Capacity, "catalog value limit"));
        }
        self.mutation_table(alias.view.table(), id)?;
        let (changed, metadata) = self.worker.participant(|txn, worker| {
            let table = &alias.view.table().inner;
            let prior = table.catalog_get(txn, worker, &alias.native, key)?;
            let present = prior.value.is_some();
            let changed = match mutation {
                Mutation::Put => {
                    table.catalog_write(txn, worker, &alias.native, key, Some(value))?;
                    true
                }
                Mutation::Insert if !present => {
                    table.catalog_write(txn, worker, &alias.native, key, Some(value))?;
                    true
                }
                Mutation::Remove if present => {
                    table.catalog_write(txn, worker, &alias.native, key, None)?;
                    true
                }
                _ => false,
            };
            Ok((changed, prior.metadata))
        })?;
        self.worker.protocol.observe(metadata);
        if lock_now {
            self.lock()?;
        }
        Ok(changed)
    }
    pub fn catalog_scan(
        &mut self,
        alias: &CatalogAlias,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<VersionedScan> {
        let alias = self.alias(alias)?;
        for bound in [lower, upper] {
            if let Bound::Included(key) | Bound::Excluded(key) = bound {
                if key.len() > sto_core::limits::MAX_KEY + 1 {
                    return Err(error(ErrorKind::Capacity, "catalog bound limit"));
                }
            }
        }
        if limit > 4096 {
            return Err(error(ErrorKind::Capacity, "catalog row limit"));
        }
        if !sto_core::catalog::contains_range(alias.view.prefix(), lower, upper) {
            return Err(invalid("range outside catalog alias"));
        }
        let read = self.worker.participant(|txn, worker| {
            alias.view.table().inner.catalog_scan(
                txn,
                worker,
                &alias.native,
                request(lower, upper, reverse, limit),
            )
        })?;
        let dependency = read.dependency.unwrap_or(MakoTimestamp::ZERO);
        self.worker.protocol.dependency = self.worker.protocol.dependency.max(dependency);
        Ok(VersionedScan {
            read_dependency: dependency,
            rows: read
                .rows
                .into_iter()
                .map(|row| VersionedRow {
                    key: row.key,
                    value: row.value.as_ref().to_vec(),
                    commit_time: row.metadata.unwrap_or_default(),
                })
                .collect(),
        })
    }
}
