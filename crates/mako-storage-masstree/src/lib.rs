//! Masstree implementation of the distributed storage contract. STO keeps its
//! existing affine ownership and locks; this adapter introduces no raw lifetimes.
#![forbid(unsafe_code)]

use mako_storage_api as api;
use std::{any::Any, ops::Bound, sync::Arc};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;
use sto_masstree_api::native;
mod catalog_view;
mod catalog_alias;

pub fn error(e: native::Error) -> api::Error {
    api::Error {
        kind: match e.kind {
            native::ErrorKind::Conflict => api::ErrorKind::Conflict,
            native::ErrorKind::Capacity => api::ErrorKind::Capacity,
            native::ErrorKind::UnknownOutcome => api::ErrorKind::UnknownOutcome,
            native::ErrorKind::CommittedFailure => api::ErrorKind::CommittedFailure,
            native::ErrorKind::InvalidUse => api::ErrorKind::InvalidUse,
            native::ErrorKind::Fatal => api::ErrorKind::Fatal,
        },
        message: e.message,
    }
}
pub fn database() -> api::Result<api::Database> {
    Ok(api::Database::new(Masstree(
        native::Database::new(native::DatabaseConfig {
            // A missing-key read followed by an insert retains an absence
            // predicate, a row item and insertion leaf bookkeeping. Budget
            // these separately from physical row locks so that large atomic
            // batches do not lose capacity when exact absence is validated.
            max_items_per_txn: 60_000,
            max_locks_per_txn: 20_000,
            ..native::DatabaseConfig::default()
        })
        .map_err(error)?,
    )))
}
struct Masstree(native::Database);
impl api::Backend for Masstree {
    fn capture_catalog_read_view(
        &self,
        table: &api::Table,
        prefix: &[u8],
    ) -> api::Result<Arc<dyn api::CatalogReadViewBackend>> {
        Ok(Arc::new(catalog_view::View(
            self.0.capture_catalog_read_view(native_table(table)?, prefix).map_err(error)?,
        )))
    }
    fn capture_read_view(&self) -> api::Result<Arc<dyn api::OwnedReadViewBackend>> {
        Ok(Arc::new(View(self.0.capture_read_view().map_err(error)?)))
    }
    fn kind(&self) -> api::EngineKind {
        api::EngineKind::Masstree
    }
    fn as_any(&self) -> &dyn Any {
        &self.0
    }
    fn worker(&self) -> api::Result<Box<dyn api::WorkerBackend>> {
        Ok(Box::new(Worker(self.0.worker().map_err(error)?)))
    }
}
struct Table(native::Table);
impl api::TableBackend for Table {
    fn as_any(&self) -> &dyn Any {
        &self.0
    }
    fn len(&self) -> u64 {
        self.0.len()
    }
}
fn native_table(table: &api::Table) -> api::Result<&native::Table> {
    table
        .as_any()
        .downcast_ref()
        .ok_or_else(|| api::Error::invalid("foreign engine table"))
}
struct Worker(native::Worker);
impl api::WorkerBackend for Worker {
    fn checkpoint_page(
        &mut self,
        table: &api::Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> api::Result<api::CheckpointPage> {
        let page = self
            .0
            .checkpoint_page(native_table(table)?, after, limit)
            .map_err(error)?;
        Ok(api::CheckpointPage {
            rows: page
                .rows
                .into_iter()
                .map(|row| api::CheckpointRow {
                    key: row.key,
                    value: row.value,
                    commit_time: row.commit_time,
                })
                .collect(),
            end: page.end,
        })
    }
    fn create_table(&mut self, _: api::TableConfig) -> api::Result<Arc<dyn api::TableBackend>> {
        Ok(Arc::new(Table(
            self.0
                .create_table(native::TableConfig::default())
                .map_err(error)?,
        )))
    }
    fn begin(&mut self) -> api::Result<Box<dyn api::LocalTransaction + '_>> {
        Ok(Box::new(Local(self.0.begin().map_err(error)?)))
    }
    fn begin_participant(
        &mut self,
        term: u32,
    ) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        Ok(Box::new(Participant(
            self.0.begin_participant(term).map_err(error)?,
        )))
    }
    fn resume_participant(&mut self) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        Ok(Box::new(Participant(
            self.0.resume_participant().map_err(error)?,
        )))
    }
    fn replay(
        &mut self,
        table: &api::Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> api::Result<()> {
        self.0
            .replay(native_table(table)?, key, value, commit_time)
            .map_err(error)
    }
    fn abort(&mut self) -> api::Result<()> {
        self.0.abort().map_err(error)
    }
}
struct Local<'a>(native::Transaction<'a>);
impl api::LocalTransaction for Local<'_> {
    fn get(&mut self, t: &api::Table, k: &[u8]) -> api::Result<Option<Vec<u8>>> {
        self.0.get(native_table(t)?, k).map_err(error)
    }
    fn put(&mut self, t: &api::Table, k: &[u8], v: &[u8]) -> api::Result<()> {
        self.0.put(native_table(t)?, k, v).map_err(error)
    }
    fn insert(&mut self, t: &api::Table, k: &[u8], v: &[u8]) -> api::Result<bool> {
        self.0.insert(native_table(t)?, k, v).map_err(error)
    }
    fn remove(&mut self, t: &api::Table, k: &[u8]) -> api::Result<bool> {
        self.0.remove(native_table(t)?, k).map_err(error)
    }
    fn scan(
        &mut self,
        t: &api::Table,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        rev: bool,
        limit: usize,
    ) -> api::Result<Vec<api::Row>> {
        self.0
            .scan(native_table(t)?, lo, hi, rev, limit)
            .map_err(error)
    }
    fn commit(self: Box<Self>) -> api::Result<()> {
        self.0.commit().map_err(error)
    }
    fn abort(self: Box<Self>) -> api::Result<()> {
        self.0.abort().map_err(error)
    }
}
struct View(Arc<native::OwnedReadView>);
fn view_facts(facts: native::ReadViewFacts) -> api::ReadViewCheck {
    api::ReadViewCheck {
        captured_generation: facts.captured_generation,
        current_generation: facts.current_generation,
        captured_epoch: facts.captured_epoch,
        current_epoch: facts.current_epoch,
        writers: facts.writers,
    }
}
impl api::OwnedReadViewBackend for View {
    fn check_lifetime(&self) -> api::Result<()> {
        self.0.check_lifetime().map_err(error)
    }
    fn read_view_facts(&self) -> api::Result<api::ReadViewCheck> {
        self.0.read_view_facts().map(view_facts).map_err(error)
    }
    fn get(&self, table: &api::Table, key: &[u8]) -> api::Result<api::VersionedValue> {
        self.0
            .get(native_table(table)?, key)
            .map(|row| api::VersionedValue {
                value: row.value,
                commit_time: row.commit_time,
            })
            .map_err(error)
    }
    fn scan(
        &self,
        table: &api::Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<Vec<api::VersionedRow>> {
        self.0
            .scan(native_table(table)?, lower, upper, reverse, limit)
            .map(|rows| {
                rows.into_iter()
                    .map(|row| api::VersionedRow {
                        key: row.key,
                        value: row.value,
                        commit_time: row.commit_time,
                    })
                    .collect()
            })
            .map_err(error)
    }
}
struct Participant<'a>(native::Participant<'a>);
impl api::ParticipantBackend for Participant<'_> {
    fn bind_catalog_view(
        &mut self,
        view: Arc<dyn api::CatalogReadViewBackend>,
    ) -> api::Result<api::CatalogAlias> {
        let view = view
            .as_any()
            .downcast_ref::<catalog_view::View>()
            .ok_or_else(|| api::Error::invalid("foreign catalog view backend"))?;
        Ok(api::CatalogAlias::new(catalog_alias::Alias(
            self.0.bind_catalog_view(view.0.clone()).map_err(error)?,
        )))
    }
    fn stage_catalog_writer(
        &mut self,
        alias: &api::CatalogAlias,
        attempt: u64,
    ) -> api::Result<api::CatalogWriterAdmission> {
        self.0
            .stage_catalog_writer(catalog_alias::native_alias(alias)?, attempt)
            .map_err(error)
    }
    fn confirm_catalog_writer(
        &mut self,
        alias: &api::CatalogAlias,
        attempt: u64,
    ) -> api::Result<()> {
        self.0
            .confirm_catalog_writer(catalog_alias::native_alias(alias)?, attempt)
            .map_err(error)
    }
    fn cancel_catalog_writer(
        &mut self,
        alias: &api::CatalogAlias,
        attempt: u64,
    ) -> api::Result<()> {
        self.0
            .cancel_catalog_writer(catalog_alias::native_alias(alias)?, attempt)
            .map_err(error)
    }
    fn catalog_get(
        &mut self,
        alias: &api::CatalogAlias,
        key: &[u8],
    ) -> api::Result<api::VersionedValue> {
        self.0
            .catalog_get(catalog_alias::native_alias(alias)?, key)
            .map(catalog_alias::value)
            .map_err(error)
    }
    fn catalog_mutate(
        &mut self,
        alias: &api::CatalogAlias,
        id: u16,
        mutation: api::Mutation,
        key: &[u8],
        value: &[u8],
        lock_now: bool,
    ) -> api::Result<bool> {
        let mutation = match mutation {
            api::Mutation::Put => native::Mutation::Put,
            api::Mutation::Insert => native::Mutation::Insert,
            api::Mutation::Remove => native::Mutation::Remove,
        };
        self.0
            .catalog_mutate(
                catalog_alias::native_alias(alias)?,
                id,
                mutation,
                key,
                value,
                lock_now,
            )
            .map_err(error)
    }
    fn catalog_scan(
        &mut self,
        alias: &api::CatalogAlias,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<api::VersionedScan> {
        self.0
            .catalog_scan(
                catalog_alias::native_alias(alias)?,
                lower,
                upper,
                reverse,
                limit,
            )
            .map(catalog_alias::scan)
            .map_err(error)
    }
    fn capture_read_view(&mut self) -> api::Result<()> {
        self.0.capture_read_view().map_err(error)
    }
    fn check_read_view(&mut self) -> api::Result<api::ReadViewCheck> {
        self.0.check_read_view().map(view_facts).map_err(error)
    }
    fn seal_read_view(&mut self) -> api::Result<()> {
        self.0.seal_read_view().map_err(error)
    }
    fn export_read_view(&mut self) -> api::Result<Arc<dyn api::OwnedReadViewBackend>> {
        Ok(Arc::new(View(self.0.export_read_view().map_err(error)?)))
    }

    fn get(&mut self, t: &api::Table, k: &[u8]) -> api::Result<api::VersionedValue> {
        let v = self.0.get(native_table(t)?, k).map_err(error)?;
        Ok(api::VersionedValue {
            value: v.value,
            commit_time: v.commit_time,
        })
    }
    fn mutate(
        &mut self,
        t: &api::Table,
        id: u16,
        m: api::Mutation,
        k: &[u8],
        v: &[u8],
        lock: bool,
    ) -> api::Result<bool> {
        let m = match m {
            api::Mutation::Put => native::Mutation::Put,
            api::Mutation::Insert => native::Mutation::Insert,
            api::Mutation::Remove => native::Mutation::Remove,
        };
        self.0
            .mutate(native_table(t)?, id, m, k, v, lock)
            .map_err(error)
    }
    fn scan(
        &mut self,
        t: &api::Table,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        rev: bool,
        limit: usize,
    ) -> api::Result<api::VersionedScan> {
        let scan = self
            .0
            .scan(native_table(t)?, lo, hi, rev, limit)
            .map_err(error)?;
        Ok(api::VersionedScan {
            rows: scan
                .rows
                .into_iter()
                .map(|r| api::VersionedRow {
                    key: r.key,
                    value: r.value,
                    commit_time: r.commit_time,
                })
                .collect(),
            read_dependency: scan.read_dependency,
        })
    }
    fn lock(&mut self) -> api::Result<()> {
        self.0.lock().map_err(error)
    }
    fn timestamp(&mut self) -> api::Result<MakoTimestamp> {
        self.0.timestamp().map_err(error)
    }
    fn validate(&mut self) -> api::Result<()> {
        self.0.validate().map_err(error)
    }
    fn prepared_rows(&mut self, commit_time: CommitTime) -> api::Result<Vec<api::RedoRow>> {
        self.0
            .prepared_rows(commit_time.timestamp())
            .map_err(error)
            .map(|rows| {
                rows.into_iter()
                    .map(|row| api::RedoRow {
                        table: row.table,
                        key: row.key,
                        value: row.value,
                        commit_time: row.commit_time,
                    })
                    .collect()
            })
    }

    fn install(&mut self, timestamp: MakoTimestamp) -> api::Result<()> {
        self.0.install(timestamp).map_err(error)
    }
    fn finish(self: Box<Self>, committed: bool) -> api::Result<api::ParticipantReport> {
        let r = self.0.finish(committed).map_err(error)?;
        Ok(api::ParticipantReport {
            disposition: r.disposition,
            phase: r.phase,
            commit_time: r.commit_time,
            read_dependency: r.read_dependency,
            empty: r.empty,
        })
    }
    fn retain(self: Box<Self>) {
        self.0.retain()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounded_catalog_views() {
        mako_storage_api::conformance::bounded_catalog_views(&super::database().unwrap());
    }
    #[test]
    fn catalog_view_capacity() {
        mako_storage_api::conformance::catalog_view_capacity(&super::database().unwrap());
    }
    #[test]
    fn masstree_retained_read_view_contract() {
        mako_storage_api::conformance::retained_read_view_survives_later_writes(
            &super::database().unwrap(),
        );
    }
    #[test]
    fn independent_read_views() {
        mako_storage_api::conformance::independent_read_views_preserve_active_participants(
            &super::database().unwrap(),
        );
    }
    #[test]
    fn masstree_contract() {
        mako_storage_api::conformance::run(&super::database().unwrap());
    }
}
