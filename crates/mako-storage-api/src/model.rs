//! Deterministic in-memory specification adapter for protocol/conformance tests.
//! Coarse table predicates deliberately permit extra conflicts. This is not a
//! production OCC implementation or a durable storage backend.
use super::*;
use std::{collections::BTreeMap, sync::Mutex};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::redo;

type Key = (u64, Vec<u8>);
#[derive(Clone, Default)]
struct Cell {
    value: Option<Vec<u8>>,
    commit_time: CommitTime,
    generation: u64,
}
#[derive(Default)]
struct Tree {
    rows: BTreeMap<Vec<u8>, Cell>,
    // Exact repeat evidence, also for a decision hidden by a newer version.
    past: BTreeMap<(Vec<u8>, MakoTimestamp), VersionedValue>,
    generation: u64,
}
impl Tree {
    fn install(&mut self, key: Vec<u8>, value: Option<Vec<u8>>, time: CommitTime) {
        let cell = self.rows.entry(key.clone()).or_default();
        if !cell.commit_time.is_zero() {
            assert!(time.timestamp() > cell.commit_time.timestamp());
            self.past.insert(
                (key, cell.commit_time.timestamp()),
                VersionedValue {
                    value: cell.value.take(),
                    commit_time: cell.commit_time,
                },
            );
        }
        cell.value = value;
        cell.commit_time = time;
        cell.generation += 1;
        self.generation += 1;
    }
}
#[derive(Default)]
struct State {
    tables: BTreeMap<u64, Tree>,
    locks: BTreeMap<Key, u64>,
    ranges: BTreeMap<u64, u64>,
    next_worker: u64,
    clock: MakoTimestamp,
}
#[derive(Clone, Default)]
struct Model(Arc<Mutex<State>>);
pub fn database() -> Database {
    Database::new(Model::default())
}
impl Backend for Model {
    fn kind(&self) -> EngineKind {
        EngineKind::Model
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn worker(&self) -> Result<Box<dyn WorkerBackend>> {
        let mut state = self.0.lock().unwrap();
        state.next_worker += 1;
        Ok(Box::new(ModelWorker {
            state: self.0.clone(),
            owner: state.next_worker,
            attempt: None,
        }))
    }
}
struct ModelTable {
    state: Arc<Mutex<State>>,
    id: u64,
}
impl TableBackend for ModelTable {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn len(&self) -> u64 {
        self.state.lock().unwrap().tables[&self.id]
            .rows
            .values()
            .filter(|c| c.value.is_some())
            .count() as u64
    }
}
#[derive(Default)]
struct Attempt {
    term: u32,
    dependency: MakoTimestamp,
    reads: BTreeMap<Key, u64>,
    scans: BTreeMap<u64, u64>,
    writes: BTreeMap<Key, (u16, Option<Vec<u8>>)>,
    validated: bool,
    installed: bool,
    doomed: bool,
}
struct ModelWorker {
    state: Arc<Mutex<State>>,
    owner: u64,
    attempt: Option<Attempt>,
}
fn conflict() -> Error {
    Error {
        kind: ErrorKind::Conflict,
        message: "model conflict".into(),
    }
}
impl ModelWorker {
    fn table(&self, table: &Table) -> Result<u64> {
        let table = table
            .as_any()
            .downcast_ref::<ModelTable>()
            .ok_or_else(|| Error::invalid("foreign table backend"))?;
        if !Arc::ptr_eq(&table.state, &self.state) {
            return Err(Error::invalid("foreign database table"));
        }
        Ok(table.id)
    }
    fn begin_attempt(&mut self, term: u32) -> Result<Guard<'_>> {
        if self.attempt.is_some() {
            return Err(Error::invalid("busy worker or invalid term"));
        }
        self.attempt = Some(Attempt {
            term,
            ..Attempt::default()
        });
        Ok(Guard {
            worker: self,
            retained: false,
        })
    }
    fn release(&mut self) {
        self.attempt.take();
        let mut state = self.state.lock().unwrap();
        state.locks.retain(|_, owner| *owner != self.owner);
        state.ranges.retain(|_, owner| *owner != self.owner);
    }
}
impl Drop for ModelWorker {
    fn drop(&mut self) {
        self.release();
    }
}
impl WorkerBackend for ModelWorker {
    fn checkpoint_page(
        &mut self,
        table: &Table,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<CheckpointPage> {
        if self.attempt.is_some() || limit == 0 {
            return Err(Error::invalid("invalid checkpoint worker/page"));
        }
        let id = self.table(table)?;
        let state = self.state.lock().unwrap();
        let mut iter = state.tables[&id]
            .rows
            .iter()
            .filter(|(key, _)| after.is_none_or(|a| key.as_slice() > a));
        let rows = iter
            .by_ref()
            .take(limit)
            .map(|(key, cell)| CheckpointRow {
                key: key.clone(),
                value: cell.value.clone(),
                commit_time: cell.commit_time,
            })
            .collect();
        Ok(CheckpointPage {
            rows,
            end: iter.next().is_none(),
        })
    }
    fn create_table(&mut self, _: TableConfig) -> Result<Arc<dyn TableBackend>> {
        if self.attempt.is_some() {
            return Err(Error::invalid("busy worker"));
        }
        let mut state = self.state.lock().unwrap();
        let id = state.tables.len() as u64 + 1;
        state.tables.insert(id, Tree::default());
        Ok(Arc::new(ModelTable {
            state: self.state.clone(),
            id,
        }))
    }
    fn begin(&mut self) -> Result<Box<dyn LocalTransaction + '_>> {
        Ok(Box::new(self.begin_attempt(0)?))
    }
    fn begin_participant(&mut self, term: u32) -> Result<Box<dyn ParticipantBackend + '_>> {
        Ok(Box::new(self.begin_attempt(term)?))
    }
    fn resume_participant(&mut self) -> Result<Box<dyn ParticipantBackend + '_>> {
        if self.attempt.is_none() {
            return Err(Error::invalid("no retained participant"));
        }
        Ok(Box::new(Guard {
            worker: self,
            retained: false,
        }))
    }
    fn replay(
        &mut self,
        table: &Table,
        key: &[u8],
        value: Option<&[u8]>,
        commit_time: CommitTime,
    ) -> Result<()> {
        let id = self.table(table)?;
        if self.attempt.is_some() {
            return Err(Error::invalid("replay on busy worker"));
        }
        let row = RedoRow {
            table: 1,
            key: key.to_vec(),
            value: value.map(Vec::from),
            commit_time,
        };
        row.validate().map_err(|e| Error::invalid(e.to_string()))?;
        let mut state = self.state.lock().unwrap();
        if state.locks.contains_key(&(id, key.to_vec())) || state.ranges.contains_key(&id) {
            return Err(conflict());
        }
        state.clock = state.clock.max(commit_time.timestamp());
        let tree = state.tables.get_mut(&id).unwrap();
        if let Some(c) = tree
            .rows
            .get(key)
            .filter(|c| !row.supersedes(c.commit_time))
        {
            let (prior, bytes) = if c.commit_time.timestamp() == commit_time.timestamp() {
                (c.commit_time, &c.value)
            } else {
                let old = tree
                    .past
                    .get(&(row.key, commit_time.timestamp()))
                    .ok_or_else(conflict)?;
                (old.commit_time, &old.value)
            };
            return if prior == commit_time && *bytes == row.value {
                Ok(())
            } else {
                Err(Error {
                    kind: ErrorKind::Corruption,
                    message: "conflicting replay at the same row timestamp".into(),
                })
            };
        }
        tree.install(row.key, row.value, commit_time);
        Ok(())
    }
    fn abort(&mut self) -> Result<()> {
        self.release();
        Ok(())
    }
}
struct Guard<'a> {
    worker: &'a mut ModelWorker,
    retained: bool,
}
impl Guard<'_> {
    fn attempt(&mut self) -> Result<&mut Attempt> {
        let a = self
            .worker
            .attempt
            .as_mut()
            .ok_or_else(|| Error::invalid("no participant"))?;
        if a.doomed {
            return Err(conflict());
        }
        Ok(a)
    }
    fn mutable(&mut self) -> Result<()> {
        if self.attempt()?.validated {
            return Err(Error::invalid("sealed participant"));
        }
        Ok(())
    }
    fn read(&mut self, table: &Table, key: &[u8]) -> Result<VersionedValue> {
        self.mutable()?;
        let id = self.worker.table(table)?;
        let state = self.worker.state.lock().unwrap();
        let owned = (id, key.to_vec());
        let a = self.worker.attempt.as_mut().unwrap();
        if state
            .locks
            .get(&owned)
            .is_some_and(|owner| *owner != self.worker.owner)
        {
            a.doomed = true;
            return Err(conflict());
        }
        let cell = state.tables[&id].rows.get(key).cloned().unwrap_or_default();
        if a.reads.get(&owned).is_some_and(|v| *v != cell.generation) {
            a.doomed = true;
            return Err(conflict());
        }
        a.reads.insert(owned.clone(), cell.generation);
        a.dependency = a.dependency.max(cell.commit_time.timestamp());
        Ok(VersionedValue {
            value: a.writes.get(&owned).map_or(cell.value, |(_, v)| v.clone()),
            commit_time: cell.commit_time,
        })
    }
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if !self.retained {
            self.worker.release();
        }
    }
}
impl ParticipantBackend for Guard<'_> {
    fn get(&mut self, table: &Table, key: &[u8]) -> Result<VersionedValue> {
        self.read(table, key)
    }
    fn mutate(
        &mut self,
        table: &Table,
        table_id: u16,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
        lock_now: bool,
    ) -> Result<bool> {
        self.mutable()?;
        RedoRow {
            table: table_id,
            key: key.to_vec(),
            value: Some(value.to_vec()),
            commit_time: CommitTime::new(
                MakoTimestamp::new(1, 0, 1).unwrap(),
                DistributedTerm::new(0).unwrap(),
            ),
        }
        .validate()
        .map_err(|e| Error::invalid(e.to_string()))?;
        let old = self.read(table, key)?;
        if (mutation == Mutation::Insert && old.value.is_some())
            || (mutation == Mutation::Remove && old.value.is_none())
        {
            return Ok(false);
        }
        let id = self.worker.table(table)?;
        self.attempt()?.writes.insert(
            (id, key.to_vec()),
            (
                table_id,
                (mutation != Mutation::Remove).then(|| value.to_vec()),
            ),
        );
        if lock_now {
            self.lock()?;
        }
        Ok(true)
    }
    fn scan(
        &mut self,
        table: &Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<VersionedScan> {
        self.mutable()?;
        let id = self.worker.table(table)?;
        let state = self.worker.state.lock().unwrap();
        let a = self.worker.attempt.as_mut().unwrap();
        if state
            .locks
            .iter()
            .any(|((t, _), owner)| *t == id && *owner != self.worker.owner)
        {
            a.doomed = true;
            return Err(conflict());
        }
        let tree = &state.tables[&id];
        if a.scans.get(&id).is_some_and(|v| *v != tree.generation) {
            a.doomed = true;
            return Err(conflict());
        }
        a.scans.insert(id, tree.generation);
        let in_range = |key: &[u8]| {
            (match lower {
                Bound::Included(lo) => key >= lo,
                Bound::Excluded(lo) => key > lo,
                Bound::Unbounded => true,
            }) && (match upper {
                Bound::Included(hi) => key <= hi,
                Bound::Excluded(hi) => key < hi,
                Bound::Unbounded => true,
            })
        };
        let mut rows = BTreeMap::new();
        for (key, cell) in &tree.rows {
            if in_range(key) {
                a.dependency = a.dependency.max(cell.commit_time.timestamp());
                if let Some(value) = &cell.value {
                    rows.insert(key.clone(), (value.clone(), cell.commit_time));
                }
            }
        }
        for ((t, key), (_, value)) in &a.writes {
            if *t == id && in_range(key) {
                if let Some(value) = value {
                    rows.insert(
                        key.clone(),
                        (
                            value.clone(),
                            tree.rows
                                .get(key)
                                .map_or(CommitTime::ZERO, |c| c.commit_time),
                        ),
                    );
                } else {
                    rows.remove(key);
                }
            }
        }
        let mut rows: Vec<_> = rows
            .into_iter()
            .map(|(key, (value, commit_time))| VersionedRow {
                key,
                value,
                commit_time,
            })
            .collect();
        if reverse {
            rows.reverse();
        }
        rows.truncate(limit);
        Ok(VersionedScan {
            rows,
            read_dependency: a.dependency,
        })
    }
    fn lock(&mut self) -> Result<()> {
        self.mutable()?;
        let mut state = self.worker.state.lock().unwrap();
        let a = self.worker.attempt.as_mut().unwrap();
        let owner = self.worker.owner;
        if a.writes.keys().any(|k| {
            state.locks.get(k).is_some_and(|o| *o != owner)
                || state.ranges.get(&k.0).is_some_and(|o| *o != owner)
        }) || a.scans.keys().any(|t| {
            state.ranges.get(t).is_some_and(|o| *o != owner)
                || state
                    .locks
                    .iter()
                    .any(|((table, _), o)| table == t && *o != owner)
        }) {
            a.doomed = true;
            return Err(conflict());
        }
        for key in a.writes.keys() {
            state.locks.insert(key.clone(), owner);
        }
        for table in a.scans.keys() {
            state.ranges.insert(*table, owner);
        }
        Ok(())
    }
    fn timestamp(&mut self) -> Result<MakoTimestamp> {
        self.attempt()?;
        let mut state = self.worker.state.lock().unwrap();
        let a = self.worker.attempt.as_ref().unwrap();
        state.clock = state
            .clock
            .max(a.dependency)
            .checked_successor(1)
            .ok_or_else(|| Error::invalid("timestamp exhausted"))?;
        Ok(state.clock)
    }
    fn validate(&mut self) -> Result<()> {
        self.lock()?;
        let state = self.worker.state.lock().unwrap();
        let a = self.worker.attempt.as_mut().unwrap();
        if a.reads.iter().any(|((t, k), v)| {
            state.tables[t].rows.get(k).map_or(0, |c| c.generation) != *v
                || state
                    .locks
                    .get(&(*t, k.clone()))
                    .is_some_and(|o| *o != self.worker.owner)
        }) || a
            .scans
            .iter()
            .any(|(t, v)| state.tables[t].generation != *v)
        {
            a.doomed = true;
            return Err(conflict());
        }
        a.validated = true;
        Ok(())
    }
    fn prepared_rows(&mut self, commit_time: CommitTime) -> Result<Vec<RedoRow>> {
        let a = self.attempt()?;
        if !a.validated
            || a.installed
            || commit_time.term().get() != a.term
            || commit_time.timestamp() <= a.dependency
        {
            return Err(Error::invalid("invalid prepare"));
        }
        let mut rows = a
            .writes
            .iter()
            .map(|((_, key), (table, value))| {
                let r = RedoRow {
                    table: *table,
                    key: key.clone(),
                    value: value.clone(),
                    commit_time,
                };
                r.validate().map_err(|e| Error::invalid(e.to_string()))?;
                Ok(r)
            })
            .collect::<Result<Vec<_>>>()?;
        redo::sort(&mut rows);
        Ok(rows)
    }
    fn install(&mut self, timestamp: MakoTimestamp) -> Result<()> {
        let a = self.attempt()?;
        if !a.validated || a.installed || timestamp <= a.dependency {
            return Err(Error::invalid(
                "install without validation or ordered timestamp",
            ));
        }
        let commit_time = CommitTime::new(
            timestamp,
            DistributedTerm::new(a.term).map_err(|e| Error::invalid(e.to_string()))?,
        );
        let mut state = self.worker.state.lock().unwrap();
        let a = self.worker.attempt.as_mut().unwrap();
        for ((t, k), (_, value)) in &a.writes {
            state
                .tables
                .get_mut(t)
                .unwrap()
                .install(k.clone(), value.clone(), commit_time);
        }
        state.clock = state.clock.max(timestamp);
        a.installed = true;
        Ok(())
    }
    fn finish(mut self: Box<Self>, committed: bool) -> Result<ParticipantReport> {
        let a = self.worker.attempt.as_ref().unwrap();
        if committed && !a.installed && (!a.validated || !a.writes.is_empty()) {
            return Err(Error::invalid("commit before install"));
        }
        let committed = committed || a.installed;
        self.worker.release();
        self.retained = true;
        Ok(ParticipantReport {
            disposition: if committed { 1 } else { 2 },
            empty: true,
            ..ParticipantReport::default()
        })
    }
    fn retain(mut self: Box<Self>) {
        self.retained = true;
    }
}
impl LocalTransaction for Guard<'_> {
    fn get(&mut self, t: &Table, k: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.read(t, k)?.value)
    }
    fn put(&mut self, t: &Table, k: &[u8], v: &[u8]) -> Result<()> {
        self.mutate(t, 1, Mutation::Put, k, v, false).map(|_| ())
    }
    fn insert(&mut self, t: &Table, k: &[u8], v: &[u8]) -> Result<bool> {
        self.mutate(t, 1, Mutation::Insert, k, v, false)
    }
    fn remove(&mut self, t: &Table, k: &[u8]) -> Result<bool> {
        self.mutate(t, 1, Mutation::Remove, k, &[], false)
    }
    fn scan(
        &mut self,
        t: &Table,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        rev: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        Ok(ParticipantBackend::scan(self, t, lo, hi, rev, limit)?
            .rows
            .into_iter()
            .map(|r| (r.key, r.value))
            .collect())
    }
    fn commit(mut self: Box<Self>) -> Result<()> {
        self.lock()?;
        let ts = self.timestamp()?;
        self.validate()?;
        self.install(ts)?;
        self.finish(true).map(|_| ())
    }
    fn abort(self: Box<Self>) -> Result<()> {
        self.finish(false).map(|_| ())
    }
}
