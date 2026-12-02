//! RocksDB-shaped, read-only snapshots with a relaxed HLC boundary.
use crate::*;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::wire::ReadSnapshot;

#[derive(Clone, Debug)]
pub(crate) struct SnapshotToken {
    pub database: Arc<()>,
    pub boundary: Result<ReadSnapshot>,
}
/// Newest available committed version at or below one HLC. This does not imply
/// a closed timestamp: late commits can change a later read. Routing changes
/// invalidate the handle. Historical reads cannot join read/write transactions.
pub struct SnapshotWithThreadMode<'a, D = DB> {
    db: &'a DB,
    pub(crate) token: Arc<SnapshotToken>,
    marker: PhantomData<&'a D>,
}
pub type Snapshot<'a> = SnapshotWithThreadMode<'a, DB>;
impl<'a> SnapshotWithThreadMode<'a, DB> {
    pub fn new(db: &'a DB) -> Self {
        Self {
            db,
            token: Arc::new(SnapshotToken {
                database: db.identity.clone(),
                boundary: db.backend.snapshot(),
            }),
            marker: PhantomData,
        }
    }
    /// Mako extension. Readiness/clock errors are deferred by the infallible
    /// RocksDB-shaped constructor and are also returned by every read.
    pub fn timestamp(&self) -> Result<MakoTimestamp> {
        self.token.boundary.clone().map(|b| b.timestamp)
    }
    pub fn get<K: AsRef<[u8]>>(&self, key: K) -> Result<Option<Vec<u8>>> {
        self.get_opt(key, ReadOptions::default())
    }
    pub fn get_opt<K: AsRef<[u8]>>(
        &self,
        key: K,
        mut options: ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        options.set_snapshot(self);
        self.db.get_opt(key, &options)
    }
    pub fn get_cf<K: AsRef<[u8]>>(&self, cf: &ColumnFamily, key: K) -> Result<Option<Vec<u8>>> {
        self.get_cf_opt(cf, key, ReadOptions::default())
    }
    pub fn get_cf_opt<K: AsRef<[u8]>>(
        &self,
        cf: &ColumnFamily,
        key: K,
        mut options: ReadOptions,
    ) -> Result<Option<Vec<u8>>> {
        options.set_snapshot(self);
        self.db.get_cf_opt(cf, key, &options)
    }
    pub fn multi_get<K: AsRef<[u8]>, I: IntoIterator<Item = K>>(
        &self,
        keys: I,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        self.multi_get_opt(keys, ReadOptions::default())
    }
    pub fn multi_get_opt<K: AsRef<[u8]>, I: IntoIterator<Item = K>>(
        &self,
        keys: I,
        options: ReadOptions,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        keys.into_iter()
            .map(|key| self.get_opt(key, options.clone()))
            .collect()
    }
    pub fn multi_get_cf<'b, K: AsRef<[u8]>, I: IntoIterator<Item = (&'b ColumnFamily, K)>>(
        &self,
        keys: I,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        keys.into_iter()
            .map(|(cf, key)| self.get_cf(cf, key))
            .collect()
    }
    pub fn multi_get_cf_opt<'b, K: AsRef<[u8]>, I: IntoIterator<Item = (&'b ColumnFamily, K)>>(
        &self,
        keys: I,
        options: ReadOptions,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        keys.into_iter()
            .map(|(cf, key)| self.get_cf_opt(cf, key, options.clone()))
            .collect()
    }
    pub fn iterator(&self, mode: IteratorMode<'_>) -> DBIterator<'a> {
        self.iterator_opt(mode, ReadOptions::default())
    }
    pub fn iterator_opt(&self, mode: IteratorMode<'_>, mut options: ReadOptions) -> DBIterator<'a> {
        options.set_snapshot(self);
        self.db.iterator_opt(mode, options)
    }
    pub fn iterator_cf(&self, cf: &ColumnFamily, mode: IteratorMode<'_>) -> DBIterator<'a> {
        self.iterator_cf_opt(cf, ReadOptions::default(), mode)
    }
    pub fn iterator_cf_opt(
        &self,
        cf: &ColumnFamily,
        mut options: ReadOptions,
        mode: IteratorMode<'_>,
    ) -> DBIterator<'a> {
        options.set_snapshot(self);
        self.db.iterator_cf_opt(cf, options, mode)
    }
    pub fn raw_iterator(&self) -> DBRawIterator<'a> {
        self.raw_iterator_opt(ReadOptions::default())
    }
    pub fn raw_iterator_opt(&self, mut options: ReadOptions) -> DBRawIterator<'a> {
        options.set_snapshot(self);
        self.db.raw_iterator_opt(options)
    }
    pub fn raw_iterator_cf(&self, cf: &ColumnFamily) -> DBRawIterator<'a> {
        self.raw_iterator_cf_opt(cf, ReadOptions::default())
    }
    pub fn raw_iterator_cf_opt(
        &self,
        cf: &ColumnFamily,
        mut options: ReadOptions,
    ) -> DBRawIterator<'a> {
        options.set_snapshot(self);
        self.db.raw_iterator_cf_opt(cf, options)
    }
}
impl DB {
    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot::new(self)
    }
    pub(crate) fn snapshot_read<T>(
        &self,
        token: &SnapshotToken,
        body: impl FnOnce(&mut dyn backend::Session) -> Result<T>,
    ) -> Result<T> {
        if !Arc::ptr_eq(&token.database, &self.identity) {
            return Err(Error::invalid(
                "snapshot belongs to another database handle",
            ));
        }
        let boundary = token.boundary.clone()?;
        let mut session = self.backend.begin()?;
        let result = self
            .check_admission(&*session)
            .and_then(|()| session.set_read_snapshot(boundary))
            .and_then(|()| body(&mut *session));
        let cleanup = session.rollback();
        self.remember(&cleanup);
        cleanup?;
        result
    }
    pub fn raw_iterator(&self) -> DBRawIterator<'_> {
        self.raw_iterator_opt(ReadOptions::default())
    }
    pub fn raw_iterator_opt(&self, options: ReadOptions) -> DBRawIterator<'_> {
        DBRawIterator::new(self, None, options)
    }
    pub fn raw_iterator_cf(&self, cf: &ColumnFamily) -> DBRawIterator<'_> {
        self.raw_iterator_cf_opt(cf, ReadOptions::default())
    }
    pub fn raw_iterator_cf_opt(
        &self,
        cf: &ColumnFamily,
        options: ReadOptions,
    ) -> DBRawIterator<'_> {
        DBRawIterator::new(self, Some(cf), options)
    }
}
/// Paged read-only iterator. One retained HLC/routing boundary spans all pages;
/// memory is bounded by one page, not by the size of the selected range.
/// A failure is retained in status(), never disguised as successful EOF.
pub struct DBRawIteratorWithThreadMode<'a, D = DB> {
    db: &'a DB,
    table: u64,
    token: Arc<SnapshotToken>,
    options: ReadOptions,
    rows: Vec<KVBytes>,
    position: Option<usize>,
    error: Option<Error>,
    marker: PhantomData<&'a D>,
}
pub type DBRawIterator<'a> = DBRawIteratorWithThreadMode<'a, DB>;
impl<'a> DBRawIteratorWithThreadMode<'a, DB> {
    fn new(db: &'a DB, cf: Option<&ColumnFamily>, options: ReadOptions) -> Self {
        let token = options.snapshot.clone().unwrap_or_else(|| {
            Arc::new(SnapshotToken {
                database: db.identity.clone(),
                boundary: db.backend.snapshot(),
            })
        });
        let table = db.table(cf);
        let error = table.as_ref().err().cloned().or_else(|| {
            if !Arc::ptr_eq(&token.database, &db.identity) {
                Some(Error::invalid(
                    "snapshot belongs to another database handle",
                ))
            } else {
                token.boundary.as_ref().err().cloned()
            }
        });
        Self {
            db,
            table: table.unwrap_or_default(),
            token,
            options,
            rows: Vec::new(),
            position: None,
            error,
            marker: PhantomData,
        }
    }
    pub fn valid(&self) -> bool {
        self.error.is_none() && self.position.is_some()
    }
    pub fn status(&self) -> Result<()> {
        self.error.clone().map_or(Ok(()), Err)
    }
    fn fetch(&mut self, bounds: Result<(Bound, Bound, bool)>) {
        self.position = None;
        self.rows.clear();
        if self.error.is_some() {
            return;
        }
        let result = bounds.and_then(|(lower, upper, reverse)| {
            let mut rows = self.db.snapshot_read(&self.token, |session| {
                session.scan_page(self.table, lower, upper, reverse)
            })?;
            check_iterator_rows(&rows)?;
            if reverse {
                rows.reverse();
            }
            if rows.windows(2).any(|pair| pair[0].key >= pair[1].key) {
                return Err(Error::new(ErrorKind::IOError, "unordered iterator page"));
            }
            let position = if reverse {
                rows.len().checked_sub(1)
            } else {
                (!rows.is_empty()).then_some(0)
            };
            Ok((rows, position))
        });
        match result {
            Ok((rows, position)) => {
                self.rows = rows
                    .into_iter()
                    .map(|row| (row.key.into_boxed_slice(), row.value.into_boxed_slice()))
                    .collect();
                self.position = position;
            }
            Err(error) => self.error = Some(error),
        }
    }
    pub fn seek_to_first(&mut self) {
        self.fetch(bounds(IteratorMode::Start, self.options.clone()));
    }
    pub fn seek_to_last(&mut self) {
        self.fetch(bounds(IteratorMode::End, self.options.clone()));
    }
    pub fn seek<K: AsRef<[u8]>>(&mut self, key: K) {
        self.fetch(bounds(
            IteratorMode::From(key.as_ref(), Direction::Forward),
            self.options.clone(),
        ));
    }
    pub fn seek_for_prev<K: AsRef<[u8]>>(&mut self, key: K) {
        self.fetch(bounds(
            IteratorMode::From(key.as_ref(), Direction::Reverse),
            self.options.clone(),
        ));
    }
    pub fn next(&mut self) {
        let Some(index) = self.position else {
            return;
        };
        if index + 1 < self.rows.len() {
            self.position = Some(index + 1);
            return;
        }
        let key = self.rows[index].0.to_vec();
        let next = bounds(IteratorMode::Start, self.options.clone())
            .map(|(_, upper, _)| (Bound::Excluded(key), upper, false));
        self.fetch(next);
    }
    pub fn prev(&mut self) {
        let Some(index) = self.position else {
            return;
        };
        if index > 0 {
            self.position = Some(index - 1);
            return;
        }
        let key = self.rows[index].0.to_vec();
        let prev = bounds(IteratorMode::End, self.options.clone())
            .map(|(lower, _, _)| (lower, Bound::Excluded(key), true));
        self.fetch(prev);
    }
    pub fn item(&self) -> Option<(&[u8], &[u8])> {
        self.position
            .map(|i| (self.rows[i].0.as_ref(), self.rows[i].1.as_ref()))
    }
    pub fn key(&self) -> Option<&[u8]> {
        self.item().map(|(key, _)| key)
    }
    pub fn value(&self) -> Option<&[u8]> {
        self.item().map(|(_, value)| value)
    }
}
