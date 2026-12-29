//! Masstree implementation of the distributed storage contract. STO keeps its
//! existing affine ownership and locks; this adapter introduces no raw lifetimes.
#![forbid(unsafe_code)]

use api::votes::{Reservation, Votes};
use mako_storage_api as api;
use std::{any::Any, ops::Bound, sync::Arc};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::{journal::TransactionId, redo};
use sto_masstree_api::native;

pub fn error(e: native::Error) -> api::Error {
    api::Error {
        kind: match e.kind {
            native::ErrorKind::Conflict => api::ErrorKind::Conflict,
            native::ErrorKind::Corruption => api::ErrorKind::Corruption,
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
            max_items_per_txn: 20_000,
            max_locks_per_txn: 20_000,
            ..native::DatabaseConfig::default()
        })
        .map_err(error)?,
        Arc::default(),
    )))
}
struct Masstree(native::Database, Arc<Votes>);
impl api::Backend for Masstree {
    fn kind(&self) -> api::EngineKind {
        api::EngineKind::Masstree
    }
    fn as_any(&self) -> &dyn Any {
        &self.0
    }
    fn worker(&self) -> api::Result<Box<dyn api::WorkerBackend>> {
        Ok(Box::new(Worker {
            native: self.0.worker().map_err(error)?,
            votes: self.1.clone(),
            claim: Claim::default(),
        }))
    }
    /// The live rows and their newest times are here, even while RocksDB
    /// still waits for them. Only a participant that locked them can vote.
    fn check_prepare(&self, id: TransactionId, rows: &[api::RedoRow]) -> api::Result<()> {
        self.1.check(id, rows)
    }
    fn votes_idle(&self) -> bool {
        self.1.is_empty()
    }
}
/// The engine itself has no table IDs. Zero is a local table without one.
struct Table {
    native: native::Table,
    id: u64,
}
impl api::TableBackend for Table {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn len(&self) -> u64 {
        self.native.len()
    }
    fn collect_history(&self, cutoff: MakoTimestamp) -> api::Result<()> {
        self.native
            .advance_history_retention_floor(cutoff)
            .map_err(error)
    }
}
fn table(table: &api::Table) -> api::Result<&Table> {
    table
        .as_any()
        .downcast_ref()
        .ok_or_else(|| api::Error::invalid("foreign engine table"))
}
fn native_table(t: &api::Table) -> api::Result<&native::Table> {
    Ok(&table(t)?.native)
}
struct Worker {
    // Dropped first. Its vote must not outlive the locks.
    claim: Claim,
    native: native::Worker,
    votes: Arc<Votes>,
}
/// What the current participant can vote for. The worker keeps it while the
/// participant is retained between calls.
#[derive(Default)]
struct Claim {
    vote: Option<Reservation>,
    /// Wrote a table that no journal ID names.
    unnamed: bool,
}
impl api::WorkerBackend for Worker {
    fn checkpoint_page(
        &mut self,
        table: &api::Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> api::Result<api::CheckpointPage> {
        let page = self
            .native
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
    fn create_table(
        &mut self,
        config: api::TableConfig,
    ) -> api::Result<Arc<dyn api::TableBackend>> {
        Ok(Arc::new(Table {
            native: self
                .native
                .create_table(native::TableConfig::default())
                .map_err(error)?,
            id: config.id,
        }))
    }
    fn begin(&mut self) -> api::Result<Box<dyn api::LocalTransaction + '_>> {
        Ok(Box::new(Local(self.native.begin().map_err(error)?)))
    }
    fn begin_participant(
        &mut self,
        term: u32,
    ) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        Ok(Box::new(Participant {
            native: self.native.begin_participant(term).map_err(error)?,
            certificate: Certificate::new(&self.votes, &mut self.claim),
        }))
    }
    fn resume_participant(&mut self) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        Ok(Box::new(Participant {
            native: self.native.resume_participant().map_err(error)?,
            certificate: Certificate::new(&self.votes, &mut self.claim),
        }))
    }
    fn replay(
        &mut self,
        table: &api::Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> api::Result<()> {
        self.native
            .replay(native_table(table)?, key, value, commit_time)
            .map_err(error)
    }
    fn abort(&mut self) -> api::Result<()> {
        self.claim = Claim::default();
        self.native.abort().map_err(error)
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
/// The participant's access to its worker's claim. Leaving it without `retain`
/// drops the vote, like the locks it stands for.
struct Certificate<'a> {
    votes: &'a Arc<Votes>,
    claim: &'a mut Claim,
    retained: bool,
}
impl<'a> Certificate<'a> {
    fn new(votes: &'a Arc<Votes>, claim: &'a mut Claim) -> Self {
        Self {
            votes,
            claim,
            retained: false,
        }
    }
}
impl Drop for Certificate<'_> {
    fn drop(&mut self) {
        if !self.retained {
            *self.claim = Claim::default();
        }
    }
}
struct Participant<'a> {
    // Dropped in this order, so the vote ends before the locks.
    certificate: Certificate<'a>,
    native: native::Participant<'a>,
}
impl api::ParticipantBackend for Participant<'_> {
    fn get(&mut self, t: &api::Table, k: &[u8]) -> api::Result<api::VersionedValue> {
        let v = self.native.get(native_table(t)?, k).map_err(error)?;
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
        let t = table(t)?;
        if t.id != 0 && t.id != u64::from(id) {
            return Err(api::Error::invalid("logical table ID mismatch"));
        }
        let changed = self
            .native
            .mutate(&t.native, id, m, k, v, lock)
            .map_err(error)?;
        self.certificate.claim.unnamed |= changed && t.id == 0;
        Ok(changed)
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
            .native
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
        self.native.lock().map_err(error)
    }
    fn timestamp(&mut self) -> api::Result<MakoTimestamp> {
        self.native.timestamp().map_err(error)
    }
    fn validate(&mut self) -> api::Result<()> {
        self.native.validate().map_err(error)
    }
    fn prepared_rows(&mut self, commit_time: CommitTime) -> api::Result<Vec<api::RedoRow>> {
        let mut rows = self
            .native
            .prepared_rows(commit_time.timestamp())
            .map_err(error)?
            .into_iter()
            .map(|row| api::RedoRow {
                table: row.table,
                key: row.key,
                value: row.value,
                commit_time: row.commit_time,
            })
            .collect::<Vec<_>>();
        // The engine lists tables in the order of their first use.
        redo::sort(&mut rows);
        Ok(rows)
    }
    fn prepared_rows_for(
        &mut self,
        id: TransactionId,
        commit_time: CommitTime,
    ) -> api::Result<Vec<api::RedoRow>> {
        if let Some(vote) = &self.certificate.claim.vote {
            if vote.id != id || vote.time != commit_time {
                return Err(api::Error::invalid("changed participant identity or time"));
            }
            return Ok(vote.rows.to_vec());
        }
        // A persistent vote must name the very rows whose locks we hold.
        if self.certificate.claim.unnamed {
            return Err(api::Error::invalid(
                "journal table differs from locked table",
            ));
        }
        // The engine refuses a time at or below any version it observed. Its
        // validated locks keep those versions the newest ones.
        let rows = self.prepared_rows(commit_time)?;
        let vote = self.certificate.votes.register(id, commit_time, rows)?;
        let rows = vote.rows.to_vec();
        self.certificate.claim.vote = Some(vote);
        Ok(rows)
    }

    fn install(&mut self, timestamp: MakoTimestamp) -> api::Result<()> {
        self.native.install(timestamp).map_err(error)?;
        self.certificate.claim.vote = None;
        Ok(())
    }
    fn finish(self: Box<Self>, committed: bool) -> api::Result<api::ParticipantReport> {
        let Self {
            certificate,
            native,
        } = *self;
        drop(certificate);
        let r = native.finish(committed).map_err(error)?;
        Ok(api::ParticipantReport {
            disposition: r.disposition,
            phase: r.phase,
            commit_time: r.commit_time,
            read_dependency: r.read_dependency,
            empty: r.empty,
        })
    }
    fn retain(mut self: Box<Self>) {
        self.certificate.retained = true;
        self.native.retain()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn masstree_contract() {
        mako_storage_api::conformance::run(&super::database().unwrap());
    }

    #[test]
    fn masstree_replay_collisions() {
        mako_storage_api::conformance::replay_collisions(|| super::database().unwrap());
    }
}
