//! Direct RocksDB participant for the shared distributed STO protocol.
//! Borrowed STO transactions remain in one owner thread through prepare and
//! decision. Message passing needs neither raw lifetime extension nor unsafe code.
#![forbid(unsafe_code)]
use mako_storage_api as api;
use std::{
    any::Any,
    collections::BTreeMap,
    ops::Bound,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::journal::TransactionId;
use sto_rocksdb as sto;
mod lane;
mod persistent;
use lane::{Envelope, Op, Response};

pub(crate) fn error(e: sto::Error) -> api::Error {
    api::Error {
        kind: match e {
            sto::Error::Conflict | sto::Error::AlreadyExists | sto::Error::StaleCommitTime => {
                api::ErrorKind::Conflict
            }
            sto::Error::TooLarge | sto::Error::VersionExhausted => api::ErrorKind::Capacity,
            sto::Error::InvalidCommand(_)
            | sto::Error::InvalidState(_)
            | sto::Error::UnknownTable(_) => api::ErrorKind::InvalidUse,
            sto::Error::Corruption(_) => api::ErrorKind::Corruption,
            sto::Error::Busy(_) => api::ErrorKind::Busy,
            sto::Error::SnapshotTooOld { .. } => api::ErrorKind::SnapshotTooOld,
            _ => api::ErrorKind::Fatal,
        },
        message: e.to_string(),
    }
}
fn unavailable() -> api::Error {
    api::Error {
        kind: api::ErrorKind::Fatal,
        message: "RocksDB owner lane stopped".into(),
    }
}
struct Shared {
    db: Arc<sto::Database>,
    next_table: AtomicU64,
    votes: Arc<api::votes::Votes>,
}
impl Shared {
    fn timestamp(&self, dependency: MakoTimestamp) -> api::Result<MakoTimestamp> {
        let floor = dependency.max(self.db.distributed_clock().map_err(error)?);
        sto_core::clock::distributed::global_distributed()
            .reserve_after(floor)
            .map_err(|e| api::Error {
                kind: api::ErrorKind::Capacity,
                message: e.to_string(),
            })
    }
}
pub fn database(path: impl AsRef<Path>, owner: u64, durable: bool) -> api::Result<api::Database> {
    let db = sto::Database::open_distributed(path, owner, durable).map_err(error)?;
    wrap_database(db)
}
pub fn database_with_tables(
    path: impl AsRef<Path>,
    owner: u64,
    durable: bool,
    tables: &[sto::Table],
) -> api::Result<api::Database> {
    wrap_database(
        sto::Database::open_distributed_with_tables(path, owner, durable, tables).map_err(error)?,
    )
}
pub fn database_with_placement(
    path: impl AsRef<Path>,
    owner: u64,
    durable: bool,
    tables: &[sto::Table],
    placement: sto::Placement,
) -> api::Result<api::Database> {
    wrap_database(
        sto::Database::open_with_placement(path, owner, durable, tables, placement)
            .map_err(error)?,
    )
}

pub fn backing_with_placement(
    path: impl AsRef<Path>,
    owner: u64,
    durable: bool,
    tables: &[sto::Table],
    placement: sto::Placement,
) -> api::Result<Arc<dyn api::PersistentApplication>> {
    Ok(Arc::new(persistent::Application(
        sto::Database::open_with_placement(path, owner, durable, tables, placement)
            .map_err(error)?,
    )))
}

/// Attach the adapter to a database opened under a recovery inspection lease.
pub fn wrap_database(db: Arc<sto::Database>) -> api::Result<api::Database> {
    let next_table = db
        .list_tables()
        .map_err(error)?
        .iter()
        .map(|t| t.id)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| api::Error::invalid("table IDs exhausted"))?;
    sto_core::clock::distributed::global_distributed()
        .observe(db.distributed_clock().map_err(error)?);
    Ok(api::Database::new(Rocks(Arc::new(Shared {
        db,
        next_table: AtomicU64::new(next_table),
        votes: Arc::default(),
    }))))
}
/// Use the same inspected database as the accelerated engine's backing.
pub fn wrap_backing(db: Arc<sto::Database>) -> Arc<dyn api::PersistentApplication> {
    Arc::new(persistent::Application(db))
}
/// Open the common durable image without constructing RocksDB transaction
/// workers. A Masstree adapter can use this image as its batched backing store.
pub fn backing(
    path: impl AsRef<Path>,
    owner: u64,
    durable: bool,
) -> api::Result<Arc<dyn api::PersistentApplication>> {
    Ok(Arc::new(persistent::Application(
        sto::Database::open_distributed(path, owner, durable).map_err(error)?,
    )))
}
pub fn backing_with_tables(
    path: impl AsRef<Path>,
    owner: u64,
    durable: bool,
    tables: &[sto::Table],
) -> api::Result<Arc<dyn api::PersistentApplication>> {
    Ok(Arc::new(persistent::Application(
        sto::Database::open_distributed_with_tables(path, owner, durable, tables).map_err(error)?,
    )))
}
/// The native handle also owns atomic protocol metadata/checkpoint operations.
pub fn native_database(database: &api::Database) -> api::Result<Arc<sto::Database>> {
    database
        .as_any()
        .downcast_ref::<Arc<sto::Database>>()
        .cloned()
        .ok_or_else(|| api::Error::invalid("foreign engine"))
}
struct Rocks(Arc<Shared>);
impl api::Backend for Rocks {
    fn persistent(&self) -> Option<Arc<dyn api::PersistentApplication>> {
        Some(Arc::new(persistent::Application(self.0.db.clone())))
    }
    fn check_prepare(&self, id: TransactionId, rows: &[api::RedoRow]) -> api::Result<()> {
        self.0.votes.check(id, rows)
    }
    fn kind(&self) -> api::EngineKind {
        api::EngineKind::RocksDb
    }
    fn as_any(&self) -> &dyn Any {
        &self.0.db
    }
    fn worker(&self) -> api::Result<Box<dyn api::WorkerBackend>> {
        let (sender, receiver) = mpsc::channel();
        let (ready, startup) = mpsc::sync_channel(1);
        let shared = self.0.clone();
        #[cfg(test)]
        let failure = tests::ATTACH_FAILURE.take();
        let join = thread::Builder::new()
            .name("rocks-sto-owner".into())
            .spawn(move || match shared.db.attach_worker() {
                Ok(mut worker) => {
                    let _ = ready.send(Ok(()));
                    lane::run(&mut worker, &shared, &receiver);
                }
                Err(e) => {
                    let _ = ready.send(Err(error(e)));
                    #[cfg(test)]
                    if let Some((failed, release)) = failure {
                        failed.send(()).unwrap();
                        release
                            .recv_timeout(std::time::Duration::from_secs(20))
                            .unwrap();
                    }
                }
            })
            .map_err(|e| api::Error::invalid(e.to_string()))?;
        // Own the join even if attachment fails or the channel closes.
        let worker = Worker {
            shared: self.0.clone(),
            sender,
            join: Some(join),
            busy: false,
        };
        startup.recv().map_err(|_| unavailable())??;
        Ok(Box::new(worker))
    }
}
struct Table {
    shared: Arc<Shared>,
    id: u64,
    logical: Option<u16>,
}
impl api::TableBackend for Table {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn len(&self) -> u64 {
        self.shared.db.count(self.id).unwrap_or(0)
    }
}
struct Worker {
    shared: Arc<Shared>,
    sender: mpsc::Sender<Envelope>,
    join: Option<thread::JoinHandle<()>>,
    busy: bool,
}
impl Worker {
    fn call(&mut self, op: Op) -> api::Result<Response> {
        let (reply, receiver) = mpsc::sync_channel(1);
        self.sender
            .send(Envelope { op, reply })
            .map_err(|_| unavailable())?;
        receiver.recv().map_err(|_| unavailable())?
    }
    fn table(&self, table: &api::Table) -> api::Result<(u64, Option<u16>)> {
        let table = table
            .as_any()
            .downcast_ref::<Table>()
            .ok_or_else(|| api::Error::invalid("foreign table backend"))?;
        if !Arc::ptr_eq(&table.shared, &self.shared) {
            return Err(api::Error::invalid("foreign database table"));
        }
        Ok((table.id, table.logical))
    }
    fn finish(&mut self, committed: bool) -> api::Result<api::ParticipantReport> {
        let response = self.call(Op::Finish(committed));
        self.busy = false;
        match response? {
            Response::Report(report) => Ok(report),
            _ => Err(unavailable()),
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.call(Op::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
impl api::WorkerBackend for Worker {
    fn create_table(
        &mut self,
        config: api::TableConfig,
    ) -> api::Result<Arc<dyn api::TableBackend>> {
        if self.busy {
            return Err(api::Error::invalid("busy worker"));
        }
        let id = if config.id == 0 {
            self.shared.next_table.fetch_add(1, Ordering::AcqRel)
        } else {
            config.id
        };
        self.shared
            .next_table
            .fetch_max(id.saturating_add(1), Ordering::AcqRel);
        let logical = if config.id == 0 {
            None
        } else {
            Some(u16::try_from(id).map_err(|_| api::Error::invalid("table ID overflow"))?)
        };
        self.shared.db.distributed_table(id).map_err(error)?;
        Ok(Arc::new(Table {
            shared: self.shared.clone(),
            id,
            logical,
        }))
    }
    fn begin(&mut self) -> api::Result<Box<dyn api::LocalTransaction + '_>> {
        self.start(0)?;
        Ok(Box::new(Guard {
            worker: self,
            retained: false,
        }))
    }
    fn begin_participant(
        &mut self,
        term: u32,
    ) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        self.start(term)?;
        Ok(Box::new(Guard {
            worker: self,
            retained: false,
        }))
    }
    fn resume_participant(&mut self) -> api::Result<Box<dyn api::ParticipantBackend + '_>> {
        if !self.busy {
            return Err(api::Error::invalid("no retained participant"));
        }
        Ok(Box::new(Guard {
            worker: self,
            retained: false,
        }))
    }
    fn abort(&mut self) -> api::Result<()> {
        if self.busy {
            self.finish(false)?;
        }
        Ok(())
    }
    fn replay(
        &mut self,
        table: &api::Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> api::Result<()> {
        if self.busy {
            return Err(api::Error::invalid("replay on active worker"));
        }
        let (table, _) = self.table(table)?;
        self.shared
            .db
            .apply_distributed(
                None,
                &[sto::distributed::Row {
                    table,
                    key: key.to_vec(),
                    value: value.map(<[u8]>::to_vec),
                    commit_time,
                }],
                &Vec::new(),
            )
            .map_err(error)
    }
    fn checkpoint_page(
        &mut self,
        table: &api::Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> api::Result<api::CheckpointPage> {
        if self.busy {
            return Err(api::Error::invalid("checkpoint on active worker"));
        }
        let (table, _) = self.table(table)?;
        let (rows, end) = self
            .shared
            .db
            .distributed_page(table, after, limit)
            .map_err(error)?;
        Ok(api::CheckpointPage {
            rows: rows
                .into_iter()
                .map(|row| api::CheckpointRow {
                    key: row.key,
                    value: row.value,
                    commit_time: row.commit_time,
                })
                .collect(),
            end,
        })
    }
}
impl Worker {
    fn start(&mut self, term: u32) -> api::Result<()> {
        if self.busy {
            return Err(api::Error::invalid("busy worker or invalid term"));
        }
        self.call(Op::Begin(term))?;
        self.busy = true;
        Ok(())
    }
}
struct Guard<'a> {
    worker: &'a mut Worker,
    retained: bool,
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if !self.retained {
            let _ = self.worker.finish(false);
        }
    }
}
fn bounds(lower: Bound<&[u8]>, upper: Bound<&[u8]>) -> (Vec<u8>, Option<Vec<u8>>) {
    let successor = |k: &[u8]| {
        let mut k = k.to_vec();
        k.push(0);
        k
    };
    let lower = match lower {
        Bound::Unbounded => Vec::new(),
        Bound::Included(k) => k.to_vec(),
        Bound::Excluded(k) => successor(k),
    };
    let upper = match upper {
        Bound::Unbounded => None,
        Bound::Included(k) => Some(successor(k)),
        Bound::Excluded(k) => Some(k.to_vec()),
    };
    (lower, upper)
}
impl api::ParticipantBackend for Guard<'_> {
    fn get(&mut self, table: &api::Table, key: &[u8]) -> api::Result<api::VersionedValue> {
        let (table, _) = self.worker.table(table)?;
        match self.worker.call(Op::Get(table, key.to_vec()))? {
            Response::Value(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn mutate(
        &mut self,
        table: &api::Table,
        table_id: u16,
        mutation: api::Mutation,
        key: &[u8],
        value: &[u8],
        lock_now: bool,
    ) -> api::Result<bool> {
        let (table, logical) = self.worker.table(table)?;
        if logical.is_some_and(|id| id != table_id) {
            return Err(api::Error::invalid("logical table ID mismatch"));
        }
        if lock_now {
            return Err(api::Error::invalid(
                "RocksDB distributed locks are acquired at prepare",
            ));
        }
        match self.worker.call(Op::Mutate(
            table,
            table_id,
            mutation,
            key.to_vec(),
            value.to_vec(),
        ))? {
            Response::Bool(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn scan(
        &mut self,
        table: &api::Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<api::VersionedScan> {
        let (table, _) = self.worker.table(table)?;
        let (lower, upper) = bounds(lower, upper);
        match self
            .worker
            .call(Op::Scan(table, lower, upper, reverse, limit))?
        {
            Response::Scan(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn lock(&mut self) -> api::Result<()> {
        self.worker.call(Op::Lock)?;
        Ok(())
    }
    fn timestamp(&mut self) -> api::Result<MakoTimestamp> {
        match self.worker.call(Op::Timestamp)? {
            Response::Time(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn validate(&mut self) -> api::Result<()> {
        self.worker.call(Op::Validate)?;
        Ok(())
    }
    fn prepared_rows(&mut self, commit_time: CommitTime) -> api::Result<Vec<api::RedoRow>> {
        match self.worker.call(Op::Rows(None, commit_time))? {
            Response::Rows(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn prepared_rows_for(
        &mut self,
        id: TransactionId,
        commit_time: CommitTime,
    ) -> api::Result<Vec<api::RedoRow>> {
        match self.worker.call(Op::Rows(Some(id), commit_time))? {
            Response::Rows(v) => Ok(v),
            _ => Err(unavailable()),
        }
    }
    fn install(&mut self, timestamp: MakoTimestamp) -> api::Result<()> {
        self.worker.call(Op::Install(timestamp))?;
        Ok(())
    }
    fn finish(mut self: Box<Self>, committed: bool) -> api::Result<api::ParticipantReport> {
        self.retained = true;
        self.worker.finish(committed)
    }
    fn retain(mut self: Box<Self>) {
        self.retained = true;
    }
}
impl api::LocalTransaction for Guard<'_> {
    fn get(&mut self, table: &api::Table, key: &[u8]) -> api::Result<Option<Vec<u8>>> {
        Ok(api::ParticipantBackend::get(self, table, key)?.value)
    }
    fn put(&mut self, table: &api::Table, key: &[u8], value: &[u8]) -> api::Result<()> {
        self.local_mutate(table, api::Mutation::Put, key, value)?;
        Ok(())
    }
    fn insert(&mut self, table: &api::Table, key: &[u8], value: &[u8]) -> api::Result<bool> {
        self.local_mutate(table, api::Mutation::Insert, key, value)
    }
    fn remove(&mut self, table: &api::Table, key: &[u8]) -> api::Result<bool> {
        self.local_mutate(table, api::Mutation::Remove, key, b"")
    }
    fn scan(
        &mut self,
        table: &api::Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<Vec<api::Row>> {
        Ok(
            api::ParticipantBackend::scan(self, table, lower, upper, reverse, limit)?
                .rows
                .into_iter()
                .map(|r| (r.key, r.value))
                .collect(),
        )
    }
    fn commit(mut self: Box<Self>) -> api::Result<()> {
        api::ParticipantBackend::lock(&mut *self)?;
        let time = api::ParticipantBackend::timestamp(&mut *self)?;
        api::ParticipantBackend::validate(&mut *self)?;
        api::ParticipantBackend::install(&mut *self, time)?;
        api::ParticipantBackend::finish(self, true)?;
        Ok(())
    }
    fn abort(self: Box<Self>) -> api::Result<()> {
        api::ParticipantBackend::finish(self, false)?;
        Ok(())
    }
}
impl Guard<'_> {
    fn local_mutate(
        &mut self,
        table: &api::Table,
        mutation: api::Mutation,
        key: &[u8],
        value: &[u8],
    ) -> api::Result<bool> {
        let (id, logical) = self.worker.table(table)?;
        let logical = logical
            .unwrap_or(u16::try_from(id).map_err(|_| api::Error::invalid("table ID overflow"))?);
        api::ParticipantBackend::mutate(self, table, logical, mutation, key, value, false)
    }
}
#[cfg(test)]
mod tests {
    use std::{cell::Cell, sync::mpsc, time::Duration};
    thread_local! {
        pub(super) static ATTACH_FAILURE: Cell<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>> =
            const { Cell::new(None) };
    }

    #[test]
    fn failed_attachment_joins_the_worker_before_returning() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        let db = super::database(&path, 0, true).unwrap();
        super::native_database(&db).unwrap().fence();
        let (failed, reported) = mpsc::sync_channel(1);
        let (resume, release) = mpsc::sync_channel(1);
        let (done, result) = mpsc::sync_channel(1);
        let opener = std::thread::spawn(move || {
            ATTACH_FAILURE.set(Some((failed, release)));
            let err = db.worker().err().expect("fenced owner attached");
            drop(db);
            done.send(err).unwrap();
        });
        reported.recv_timeout(Duration::from_secs(20)).unwrap();
        let early = result.recv_timeout(Duration::from_millis(500));
        resume.send(()).unwrap();
        assert!(
            matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
            "worker detached after failed attachment: {early:?}"
        );
        let error = result.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(error.message.contains("Fenced"), "{error:?}");
        opener.join().unwrap();
        super::database(path, 0, true).unwrap().worker().unwrap();
    }

    #[test]
    fn journal_rows_cannot_relabel_a_locked_local_table() {
        use super::{api, CommitTime, TransactionId};
        let directory = tempfile::tempdir().unwrap();
        let db = super::database(directory.path(), 1, false).unwrap();
        let mut worker = db.worker().unwrap();
        worker.create_table(api::TableConfig { id: 17 }).unwrap();
        let table = worker.create_table(api::TableConfig::default()).unwrap();
        let id = TransactionId {
            coordinator: 1,
            worker: 1,
            incarnation: 1,
            attempt: 1,
            token: [0; 2],
        };
        let mut p = worker.begin_participant(0).unwrap();
        p.mutate(&table, 17, api::Mutation::Put, b"k", b"v", false)
            .unwrap();
        p.lock().unwrap();
        let time = CommitTime::new(p.timestamp().unwrap(), Default::default());
        p.validate().unwrap();
        let local = p.prepared_rows(time).unwrap();
        assert_eq!(local[0].table, 17);
        assert_eq!(
            p.prepared_rows_for(id, time).unwrap_err().kind,
            api::ErrorKind::InvalidUse
        );
        assert_eq!(
            db.check_prepare(id, &local).unwrap_err().kind,
            api::ErrorKind::Conflict
        );
        p.finish(false).unwrap();
    }

    /// Neither path builds redo, which used to be the only check of the value
    /// and table limits. The journal, a seed and Masstree refuse such rows.
    #[test]
    fn direct_commits_and_installs_keep_the_logical_row_limits() {
        use super::{api, MakoTimestamp};
        use sto_core::limits::{MAX_KEY, MAX_VALUE};
        let directory = tempfile::tempdir().unwrap();
        let db = super::database(directory.path(), 1, false).unwrap();
        let mut worker = db.worker().unwrap();
        let table = worker.create_table(api::TableConfig { id: 17 }).unwrap();
        // The caller names the logical ID of a table that has none.
        let unnamed = worker.create_table(api::TableConfig::default()).unwrap();
        let commit = |worker: &mut api::Worker, key: &[u8], value: &[u8]| {
            let mut tx = worker.begin().unwrap();
            tx.put(&table, key, value).unwrap();
            tx.commit().map_err(|e| e.kind)
        };
        let install = |worker: &mut api::Worker, table, id, key: &[u8], value: &[u8]| {
            let mut p = worker.begin_participant(0).unwrap();
            p.mutate(table, id, api::Mutation::Put, key, value, false)
                .unwrap();
            p.lock().unwrap();
            let time: MakoTimestamp = p.timestamp().unwrap();
            p.validate().unwrap();
            let result = p.install(time).map_err(|e| e.kind);
            p.finish(result.is_ok()).unwrap();
            result
        };
        let refused = Err(api::ErrorKind::InvalidUse);
        let large = vec![2; MAX_VALUE + 1];
        assert_eq!(commit(&mut worker, b"large", &large), refused);
        assert_eq!(install(&mut worker, &table, 17, b"large", &large), refused);
        for id in [0, 0x8000] {
            assert_eq!(install(&mut worker, &unnamed, id, b"k", b"v"), refused);
        }
        for (key, value) in [(b"commit", 3), (b"direct", 4)] {
            let value = vec![value; MAX_VALUE];
            if key == b"commit" {
                commit(&mut worker, key, &value).unwrap();
            } else {
                install(&mut worker, &table, 17, key, &value).unwrap();
            }
        }
        let mut tx = worker.begin().unwrap();
        assert_eq!(tx.get(&table, b"large").unwrap(), None);
        assert_eq!(tx.get(&unnamed, b"k").unwrap(), None);
        assert_eq!(tx.get(&table, b"commit").unwrap(), Some(vec![3; MAX_VALUE]));
        assert_eq!(tx.get(&table, b"direct").unwrap(), Some(vec![4; MAX_VALUE]));
        // The engine already refuses a longer key when it is written.
        let long = tx.put(&table, &vec![1; MAX_KEY + 1], b"v").unwrap_err();
        assert_eq!(long.kind, api::ErrorKind::Capacity);
        tx.abort().unwrap();
    }

    #[test]
    fn shared_contract() {
        let directory = tempfile::tempdir().unwrap();
        let db = super::database(directory.path(), 1, true).unwrap();
        mako_storage_api::conformance::run(&db);
    }

    #[test]
    fn scan_continuations_keep_the_full_dependency_and_see_staged_writes() {
        use super::{api, CommitTime, MakoTimestamp};
        use std::ops::Bound::*;

        let directory = tempfile::tempdir().unwrap();
        let db = super::database(directory.path(), 1, false).unwrap();
        let mut worker = db.worker().unwrap();
        let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
        let other = worker.create_table(api::TableConfig { id: 2 }).unwrap();
        let time = |n| MakoTimestamp::new(1 << 52, n, 1).unwrap();
        for (t, key, deleted, n) in [
            (&table, b"a\0".as_slice(), false, 1),
            (&other, b"a", false, 1),
            (&table, b"b", false, 2),
            (&table, b"c", true, 3),
            (&table, b"c\0", true, 4),
            (&table, b"a", false, 5),
            (&table, b"z", false, 6),
            (&other, b"b", false, 7),
        ] {
            let stamp = CommitTime::new(time(n), Default::default());
            worker
                .replay(t, key, (!deleted).then_some(key), stamp)
                .unwrap();
        }
        let mut p = worker.begin_participant(0).unwrap();
        let first = p
            .scan(&table, Excluded(b"a"), Included(b"c"), false, 1)
            .unwrap();
        assert_eq!(first.rows.len(), 1);
        assert_eq!(first.rows[0].key, b"a\0");
        assert_eq!(first.read_dependency, time(3)); // omitted tombstone
        assert!(p
            .mutate(&table, 1, api::Mutation::Put, b"b", b"new", false)
            .unwrap());
        let next = p
            .scan(&table, Excluded(b"a\0"), Excluded(b"c"), true, 1)
            .unwrap();
        assert_eq!(next.rows.len(), 1);
        assert_eq!(next.rows[0].key, b"b");
        assert_eq!(next.rows[0].value, b"new");
        assert_eq!(next.rows[0].commit_time.timestamp(), time(2));
        assert_eq!(next.read_dependency, time(3));

        // Widen either end, remove the upper bound, then change tables.
        for (t, lo, hi, n) in [
            (
                &table,
                Excluded(b"a".as_slice()),
                Included(b"c\0".as_slice()),
                4,
            ),
            (&table, Included(b"a"), Included(b"c\0"), 5),
            (&table, Included(b"a"), Unbounded, 6),
            (&other, Included(b"a"), Unbounded, 7),
        ] {
            let scan = p.scan(t, lo, hi, false, 1).unwrap();
            assert_eq!(scan.read_dependency, time(n));
        }
        assert_eq!(p.finish(false).unwrap().read_dependency, time(7));
        // Neither the range nor its larger maximum carries into a new attempt.
        let mut p = worker.begin_participant(0).unwrap();
        let fresh = p
            .scan(&other, Included(b"a"), Included(b"a"), true, 1)
            .unwrap();
        assert_eq!(fresh.read_dependency, time(1));
        p.finish(false).unwrap();
    }

    #[test]
    fn an_empty_continuation_still_checks_the_database_fence() {
        use std::ops::Bound::*;
        let directory = tempfile::tempdir().unwrap();
        let db = super::database(directory.path(), 1, false).unwrap();
        let mut worker = db.worker().unwrap();
        let table = worker.create_table(Default::default()).unwrap();
        let mut p = worker.begin_participant(0).unwrap();
        p.scan(&table, Unbounded, Unbounded, false, 1).unwrap();
        super::native_database(&db).unwrap().fence();
        let err = p
            .scan(&table, Excluded(b"k"), Unbounded, false, 1)
            .unwrap_err();
        assert_eq!(err.kind, super::api::ErrorKind::Fatal);
        assert!(err.message.contains("Fenced"), "{err}");
        p.finish(false).unwrap();
    }

    #[test]
    fn rocksdb_replay_collisions() {
        let directory = tempfile::tempdir().unwrap();
        let mut i = 0;
        mako_storage_api::conformance::replay_collisions(|| {
            i += 1;
            super::database(directory.path().join(i.to_string()), 1, true).unwrap()
        });
    }
}
