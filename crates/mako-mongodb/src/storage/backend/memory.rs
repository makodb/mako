//! Test storage with versioned rows. Snapshot leases retain old values without
//! copying the database at every transaction. It models the local transaction
//! contract, not crash recovery, replication, or physical storage statistics.
use std::{
    collections::{BTreeMap, HashSet},
    ops::Bound,
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use sto_rocksdb::{Error, Position, Result, MAX_COMMAND_BYTES, MAX_KEY_BYTES, MAX_OPERATIONS};

pub(crate) struct Memory {
    state: Mutex<State>,
}

struct State {
    version: u64,
    rows: BTreeMap<Vec<u8>, Vec<Row>>,
    leases: Vec<Weak<Version>>,
    workers: HashSet<std::thread::ThreadId>,
}

pub(super) struct Worker {
    database: Arc<Memory>,
    owner: std::thread::ThreadId,
}

impl Worker {
    pub(super) fn belongs_to(&self, database: &Arc<Memory>) -> bool {
        Arc::ptr_eq(&self.database, database)
    }

    pub(super) fn begin(&mut self, read_only: bool) -> Result<Transaction> {
        self.database.begin(read_only)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Ok(mut state) = self.database.lock() {
            state.workers.remove(&self.owner);
        }
    }
}

struct Row {
    version: u64,
    value: Option<Arc<[u8]>>,
}

struct Version(u64);

#[derive(Clone)]
pub(crate) struct ReadSnapshot {
    database: Arc<Memory>,
    version: Arc<Version>,
}

pub(super) struct Transaction {
    snapshot: ReadSnapshot,
    selected: Option<ReadSnapshot>,
    read_only: bool,
    failed: bool,
    reads: BTreeMap<Vec<u8>, u64>,
    writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    range_read: bool,
}

impl Memory {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                version: 1,
                rows: BTreeMap::new(),
                leases: Vec::new(),
                workers: HashSet::new(),
            }),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| Error::InvalidState("memory store is poisoned"))
    }

    pub(super) fn attach_worker(self: &Arc<Self>) -> Result<Worker> {
        let owner = std::thread::current().id();
        if !self.lock()?.workers.insert(owner) {
            return Err(Error::InvalidState(
                "worker already attached on this thread",
            ));
        }
        Ok(Worker {
            database: Arc::clone(self),
            owner,
        })
    }

    #[cfg(test)]
    pub(super) fn applied(&self) -> Result<Position> {
        Ok(Position {
            index: self.lock()?.version,
            term: 1,
        })
    }

    pub(super) fn begin(self: &Arc<Self>, read_only: bool) -> Result<Transaction> {
        let mut state = self.lock()?;
        state.leases.retain(|lease| lease.strong_count() != 0);
        let version = Arc::new(Version(state.version));
        state.leases.push(Arc::downgrade(&version));
        Ok(Transaction {
            snapshot: ReadSnapshot {
                database: Arc::clone(self),
                version,
            },
            selected: None,
            read_only,
            failed: false,
            reads: BTreeMap::new(),
            writes: BTreeMap::new(),
            range_read: false,
        })
    }
}

fn visible(history: &[Row], version: u64) -> Option<&Row> {
    let end = history.partition_point(|row| row.version <= version);
    end.checked_sub(1).map(|last| &history[last])
}

impl Transaction {
    pub(super) fn position(&self) -> Position {
        Position {
            index: self.snapshot.version.0,
            term: 1,
        }
    }

    fn fail<T>(&mut self, error: Error) -> Result<T> {
        self.failed = true;
        Err(error)
    }

    fn check(&mut self, table: u64, key: &[u8]) -> Result<()> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        if table != 1 {
            return self.fail(Error::UnknownTable(table));
        }
        if key.len() > MAX_KEY_BYTES {
            return self.fail(Error::TooLarge);
        }
        Ok(())
    }

    fn observe(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let (version, value) = {
            let state = self.snapshot.database.lock()?;
            let row = state
                .rows
                .get(key)
                .and_then(|history| visible(history, self.snapshot.version.0));
            (
                row.map_or(0, |row| row.version),
                row.and_then(|row| row.value.as_ref())
                    .map(|value| value.to_vec()),
            )
        };
        self.reads.entry(key.to_vec()).or_insert(version);
        if self.reads.len() > MAX_OPERATIONS {
            return self.fail(Error::TooLarge);
        }
        Ok(value)
    }

    pub(super) fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.check(table, key)?;
        if let Some(value) = self.writes.get(key) {
            return Ok(value.clone());
        }
        self.observe(key)
    }

    fn streaming(&mut self, table: u64, key: &[u8]) -> Result<ReadSnapshot> {
        self.check(table, key)?;
        if !self.writes.is_empty() {
            return self.fail(Error::InvalidState(
                "snapshot read requires no staged writes",
            ));
        }
        self.range_read = true;
        Ok(self.selected.as_ref().unwrap_or(&self.snapshot).clone())
    }

    pub(super) fn get_read_only(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let snapshot = self.streaming(table, key)?;
        let state = snapshot.database.lock()?;
        Ok(state
            .rows
            .get(key)
            .and_then(|history| visible(history, snapshot.version.0))
            .and_then(|row| row.value.as_ref())
            .map(|value| value.to_vec()))
    }

    fn write(&mut self, table: u64, key: &[u8], value: Option<Vec<u8>>) -> Result<()> {
        self.check(table, key)?;
        if self.read_only {
            return self.fail(Error::InvalidState("snapshot transaction is read-only"));
        }
        if !self.reads.contains_key(key) {
            self.observe(key)?;
        }
        self.writes.insert(key.to_vec(), value);
        Ok(())
    }

    pub(super) fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        if value.len() > MAX_COMMAND_BYTES {
            return self.fail(Error::TooLarge);
        }
        self.write(table, key, Some(value.to_vec()))
    }

    pub(super) fn insert(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        if self.get(table, key)?.is_some() {
            return self.fail(Error::AlreadyExists);
        }
        self.put(table, key, value)
    }

    pub(super) fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.write(table, key, None)
    }

    pub(super) fn scan(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        self.check(table, start)?;
        if let Some(end) = end {
            self.check(table, end)?;
        }
        self.range_read = true;
        if limit == 0 || end.is_some_and(|end| end <= start) {
            return Ok(Vec::new());
        }
        let mut rows = BTreeMap::new();
        let mut bytes = 0usize;
        let mut too_large = false;
        {
            let state = self.snapshot.database.lock()?;
            for (key, history) in state.rows.range::<[u8], _>((
                Bound::Included(start),
                end.map_or(Bound::Unbounded, Bound::Excluded),
            )) {
                if self.writes.contains_key(key) {
                    continue;
                }
                if let Some(value) =
                    visible(history, self.snapshot.version.0).and_then(|row| row.value.as_ref())
                {
                    bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                    if bytes > MAX_COMMAND_BYTES {
                        too_large = true;
                        break;
                    }
                    rows.insert(key.clone(), value.to_vec());
                    if rows.len() == limit {
                        break;
                    }
                }
            }
        }
        if too_large {
            return self.fail(Error::TooLarge);
        }
        for (key, value) in self.writes.range::<[u8], _>((
            Bound::Included(start),
            end.map_or(Bound::Unbounded, Bound::Excluded),
        )) {
            if let Some(value) = value {
                rows.insert(key.clone(), value.clone());
            }
        }
        let rows: Vec<_> = rows.into_iter().take(limit).collect();
        if rows
            .iter()
            .try_fold(0usize, |bytes, (key, value)| {
                bytes.checked_add(key.len())?.checked_add(value.len())
            })
            .is_none_or(|bytes| bytes > MAX_COMMAND_BYTES)
        {
            return self.fail(Error::TooLarge);
        }
        Ok(rows)
    }

    pub(super) fn visit_read_only(
        &mut self,
        table: u64,
        start: &[u8],
        end: Option<&[u8]>,
        reverse: bool,
        mut visitor: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        let snapshot = self.streaming(table, start)?;
        if let Some(end) = end {
            self.check(table, end)?;
        }
        if end.is_some_and(|end| end <= start) {
            return Ok(());
        }
        let mut previous: Option<Vec<u8>> = None;
        loop {
            // Release the lock before invoking user code. Concurrent writers
            // may commit while a streaming reader holds its version lease.
            let next = {
                let state = snapshot.database.lock()?;
                let lower = if !reverse {
                    previous
                        .as_deref()
                        .map_or(Bound::Included(start), Bound::Excluded)
                } else {
                    Bound::Included(start)
                };
                let upper = if reverse {
                    previous
                        .as_deref()
                        .or(end)
                        .map_or(Bound::Unbounded, Bound::Excluded)
                } else {
                    end.map_or(Bound::Unbounded, Bound::Excluded)
                };
                let mut range = state.rows.range::<[u8], _>((lower, upper));
                let row = |(key, history): (&Vec<u8>, &Vec<Row>)| {
                    visible(history, snapshot.version.0)
                        .and_then(|row| row.value.as_ref())
                        .map(|value| (key.clone(), Arc::clone(value)))
                };
                if reverse {
                    range.rev().find_map(row)
                } else {
                    range.find_map(row)
                }
            };
            let Some((key, value)) = next else {
                break;
            };
            if !visitor(&key, &value) {
                break;
            }
            previous = Some(key);
        }
        Ok(())
    }

    pub(super) fn capture_read_snapshot(&mut self) -> Result<ReadSnapshot> {
        if self.failed || !self.read_only || !self.writes.is_empty() {
            return self.fail(Error::InvalidState(
                "retained snapshots require a read-only transaction",
            ));
        }
        Ok(self.selected.as_ref().unwrap_or(&self.snapshot).clone())
    }

    pub(super) fn replace_read_snapshot(
        &mut self,
        snapshot: Option<ReadSnapshot>,
    ) -> Result<Option<ReadSnapshot>> {
        if self.failed || !self.read_only || !self.writes.is_empty() {
            return self.fail(Error::InvalidState(
                "retained snapshots require a read-only transaction",
            ));
        }
        if snapshot.as_ref().is_some_and(|snapshot| {
            !Arc::ptr_eq(&snapshot.database, &self.snapshot.database)
                || snapshot.version.0 > self.snapshot.version.0
        }) {
            return self.fail(Error::InvalidState(
                "retained snapshot belongs to a different read history",
            ));
        }
        Ok(std::mem::replace(&mut self.selected, snapshot))
    }

    pub(super) fn has_read_snapshot(&self) -> bool {
        self.selected.is_some()
    }

    pub(super) fn commit(self, require_read_only: bool, replicated: bool) -> Result<()> {
        if self.failed {
            return Err(Error::InvalidState("poisoned transaction"));
        }
        if (require_read_only || self.read_only) && !self.writes.is_empty() {
            return Err(Error::InvalidState(
                "read-only completion has staged writes",
            ));
        }
        let mut state = self.snapshot.database.lock()?;
        if !self.read_only {
            if self.range_read && state.version != self.snapshot.version.0 {
                return Err(Error::Conflict);
            }
            for (key, version) in &self.reads {
                if state
                    .rows
                    .get(key)
                    .and_then(|history| history.last())
                    .map_or(0, |row| row.version)
                    != *version
                {
                    return Err(Error::Conflict);
                }
            }
        }
        if self.writes.is_empty() {
            return Ok(());
        }
        let next = state
            .version
            .checked_add(1)
            .ok_or(Error::VersionExhausted)?;
        let mut bytes = 41usize;
        let mut count_delta = 0i64;
        for (key, value) in &self.writes {
            let before = state
                .rows
                .get(key)
                .and_then(|history| history.last())
                .is_some_and(|row| row.value.is_some());
            count_delta += i64::from(value.is_some()) - i64::from(before);
            bytes = bytes
                .checked_add(22)
                .and_then(|n| n.checked_add(key.len()))
                .and_then(|n| n.checked_add(value.as_ref().map_or(0, |value| 4 + value.len())))
                .ok_or(Error::TooLarge)?;
        }
        if count_delta != 0 {
            bytes = bytes.checked_add(16).ok_or(Error::TooLarge)?;
        }
        let limit = if replicated {
            sto_rocksdb::MAX_REPLICATED_BYTES
        } else {
            MAX_COMMAND_BYTES
        };
        if bytes > limit || self.writes.len() > MAX_OPERATIONS {
            return Err(Error::TooLarge);
        }
        state.leases.retain(|lease| lease.strong_count() != 0);
        let oldest = state
            .leases
            .iter()
            .filter_map(Weak::upgrade)
            .map(|version| version.0)
            .min()
            .unwrap_or(next);
        for (key, value) in self.writes {
            let history = state.rows.entry(key).or_default();
            history.push(Row {
                version: next,
                value: value.map(Arc::from),
            });
            let keep = history
                .partition_point(|row| row.version <= oldest)
                .saturating_sub(1);
            history.drain(..keep);
        }
        state.version = next;
        Ok(())
    }
}
