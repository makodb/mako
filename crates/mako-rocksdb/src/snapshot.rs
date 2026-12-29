//! RocksDB-shaped, read-only snapshots at a retained HLC.
use crate::*;
use sto_core::protocol::wire::ReadSnapshot;

#[derive(Clone, Debug)]
pub(crate) struct SnapshotToken {
    pub database: Arc<()>,
    lease: Result<backend::PinnedSnapshot>,
}
impl SnapshotToken {
    fn capture(db: &DB, at: Option<MakoTimestamp>) -> Arc<Self> {
        Arc::new(Self {
            database: db.identity.clone(),
            lease: db.backend.pin_snapshot(at),
        })
    }
    fn registration(&self) -> Result<&backend::PinnedSnapshot> {
        let lease = self.lease.as_ref().map_err(Clone::clone)?;
        lease.check_registration()?;
        Ok(lease)
    }
    pub(crate) fn check(&self) -> Result<ReadSnapshot> {
        self.lease.as_ref().map_err(Clone::clone)?.check()
    }
}
/// Newest available committed version at or below one HLC. On a single shard
/// late commits can change a later read. With several logged shards the lease
/// must pin this HLC on each touched shard or the read fails. Routing changes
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
            token: SnapshotToken::capture(db, None),
            marker: PhantomData,
        }
    }
    /// Mako extension. Readiness/clock errors are deferred by the infallible
    /// RocksDB-shaped constructor and are also returned by every read.
    pub fn timestamp(&self) -> Result<MakoTimestamp> {
        self.token.check().map(|b| b.timestamp)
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
        self.collect_snapshot(
            keys.into_iter()
                .map(|key| self.get_opt(key, options.clone())),
        )
    }
    pub fn multi_get_cf<'b, K: AsRef<[u8]>, I: IntoIterator<Item = (&'b ColumnFamily, K)>>(
        &self,
        keys: I,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        self.multi_get_cf_opt(keys, ReadOptions::default())
    }
    pub fn multi_get_cf_opt<'b, K: AsRef<[u8]>, I: IntoIterator<Item = (&'b ColumnFamily, K)>>(
        &self,
        keys: I,
        options: ReadOptions,
    ) -> Vec<Result<Option<Vec<u8>>>> {
        self.collect_snapshot(
            keys.into_iter()
                .map(|(cf, key)| self.get_cf_opt(cf, key, options.clone())),
        )
    }

    fn collect_snapshot<T>(&self, values: impl Iterator<Item = Result<T>>) -> Vec<Result<T>> {
        let results: Vec<_> = values.collect();
        // The lease covers the whole batch, including time spent obtaining
        // keys from a lazy iterator. Do not mix expired and successful rows.
        let expired = results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .find(|e| e.kind() == ErrorKind::SnapshotTooOld)
            .cloned();
        let failed = expired.or_else(|| self.token.check().err());
        // Discovery or registration itself can fail before the remote
        // pin exists. A final check of just the active pins misses that
        // failure. Preserve its cause and discard the successful prefix.
        #[cfg(feature = "rocksdb-engine")]
        let failed = failed.or_else(|| match &self.token.lease {
            Ok(backend::PinnedSnapshot::Native(pin)) if pin.is_sharded() => {
                results.iter().find_map(|row| row.as_ref().err().cloned())
            }
            _ => None,
        });
        if let Some(error) = failed {
            return results.into_iter().map(|_| Err(error.clone())).collect();
        }
        results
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
    /// Capture the newest committed versions at or below a caller-selected
    /// HLC between the cutoff and the local HLC. Each touched shard must
    /// still admit that HLC when first accessed.
    pub fn snapshot_at(&self, at: MakoTimestamp) -> Result<Snapshot<'_>> {
        let token = SnapshotToken::capture(self, Some(at));
        token.registration()?;
        Ok(SnapshotWithThreadMode {
            db: self,
            token,
            marker: PhantomData,
        })
    }

    pub fn history_status(&self) -> Result<HistoryStatus> {
        self.backend.history(None)
    }

    /// Change one or both settings through the leader's ordered log.
    pub fn set_history(&self, change: HistoryOptions) -> Result<HistoryStatus> {
        self.backend.history(Some(change))
    }

    pub fn set_history_window(&self, window: HistoryWindow) -> Result<()> {
        self.set_history(HistoryOptions {
            window: Some(window),
            ..Default::default()
        })
        .map(drop)
    }

    pub fn set_max_snapshot_age_seconds(&self, seconds: u64) -> Result<()> {
        self.set_history(HistoryOptions {
            max_snapshot_age_seconds: Some(seconds),
            ..Default::default()
        })
        .map(drop)
    }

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
        let lease = token.registration()?;
        let mut session = self.backend.begin_snapshot(lease)?;
        let result = self
            .check_admission(&*session)
            .and_then(|()| session.bind_snapshot(lease))
            .and_then(|()| body(&mut *session));
        let cleanup = session.rollback();
        self.remember(&cleanup);
        cleanup?;
        // Each native get or scan already confirmed the complete result
        // before returning it to this session. Still reject pins that have
        // expired during cleanup. Later buffered reads call token.check().
        lease.check_registration()?;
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
        let token = options
            .snapshot
            .clone()
            .unwrap_or_else(|| SnapshotToken::capture(db, None));
        let table = db.table(cf);
        let error = table.as_ref().err().cloned().or_else(|| {
            if !Arc::ptr_eq(&token.database, &db.identity) {
                Some(Error::invalid(
                    "snapshot belongs to another database handle",
                ))
            } else {
                token.registration().err()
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
        self.position.is_some() && self.status().is_ok()
    }
    pub fn status(&self) -> Result<()> {
        self.error
            .clone()
            .map_or_else(|| self.token.check().map(drop), Err)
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
        self.status().ok()?;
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
