use super::*;
use backend::{Backend, Session};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use sto_core::clock::distributed::CommitTime;

type Rows = BTreeMap<(u64, Vec<u8>), Vec<u8>>;
#[derive(Default)]
struct StateStore {
    rows: Rows,
    history: BTreeMap<u64, Rows>,
    version: u64,
    outcomes: BTreeMap<TransactionId, Outcome>,
    calls: Vec<&'static str>,
}
#[derive(Clone, Default)]
struct Model {
    state: Arc<Mutex<StateStore>>,
    sequence: Arc<AtomicU64>,
    unknown_commit: Arc<AtomicBool>,
    unknown_abort: Arc<AtomicBool>,
    fail_scan: Arc<AtomicBool>,
    fail_snapshot: Arc<AtomicBool>,
    authority: Arc<AtomicU64>,
}
impl Backend for Model {
    fn snapshot(&self) -> Result<sto_core::protocol::wire::ReadSnapshot> {
        if self.fail_snapshot.load(Ordering::Relaxed) {
            return Err(Error::new(
                ErrorKind::TryAgain,
                "snapshot admission unavailable",
            ));
        }
        Ok(sto_core::protocol::wire::ReadSnapshot {
            timestamp: sto_core::clock::MakoTimestamp::new(
                self.state.lock().unwrap().version,
                0,
                1,
            )
            .unwrap(),
            routing_version: None,
        })
    }

    fn column_families(&self) -> Vec<(String, u64)> {
        vec![("default".into(), 1), ("other".into(), 2)]
    }
    fn validate_write(&self, _: &WriteOptions) -> Result<()> {
        Ok(())
    }
    fn sync_wal(&self) -> Result<()> {
        self.state.lock().unwrap().calls.push("sync");
        Ok(())
    }
    fn begin(&self) -> Result<Box<dyn Session>> {
        self.start(false)
    }
    fn begin_read(&self, deadline: Instant) -> Result<Box<dyn Session>> {
        assert!(Instant::now() < deadline);
        self.start(true)
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        self.state
            .lock()
            .unwrap()
            .outcomes
            .get(&id)
            .copied()
            .ok_or_else(|| {
                Error::new(ErrorKind::UnknownCommit, "missing decision").with_transaction(id)
            })
    }
}
impl Model {
    fn start(&self, plain: bool) -> Result<Box<dyn Session>> {
        let mut state = self.state.lock().unwrap();
        state.calls.push("begin");
        Ok(Box::new(Attempt {
            model: self.clone(),
            plain,
            authority: match self.authority.load(Ordering::Acquire) {
                0 => None,
                term => Some(term),
            },
            id: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 1,
                attempt: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
                token: [0; 2],
            },
            rows: state.rows.clone(),
            version: state.version,
            changed: false,
            snapshot: None,
        }))
    }
}
struct Attempt {
    model: Model,
    plain: bool,
    authority: Option<u64>,
    id: TransactionId,
    rows: Rows,
    version: u64,
    changed: bool,
    snapshot: Option<sto_core::protocol::wire::ReadSnapshot>,
}
impl Attempt {
    fn visible(&self) -> Rows {
        self.snapshot.map_or_else(
            || self.rows.clone(),
            |snapshot| {
                self.model
                    .state
                    .lock()
                    .unwrap()
                    .history
                    .range(..=snapshot.timestamp.physical_us())
                    .next_back()
                    .map_or_else(BTreeMap::new, |(_, rows)| rows.clone())
            },
        )
    }
}
impl Session for Attempt {
    fn authority(&self) -> Option<u64> {
        self.authority
    }
    fn set_read_snapshot(
        &mut self,
        snapshot: sto_core::protocol::wire::ReadSnapshot,
    ) -> Result<()> {
        assert!(!self.changed);
        self.snapshot = Some(snapshot);
        Ok(())
    }

    fn id(&self) -> TransactionId {
        self.id
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.visible().get(&(table, key.to_vec())).cloned())
    }
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.rows.insert((table, key.to_vec()), value.to_vec());
        self.changed = true;
        Ok(())
    }
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.rows.remove(&(table, key.to_vec()));
        self.changed = true;
        Ok(())
    }
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        if self.model.fail_scan.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::TryAgain, "route changed"));
        }
        let visible = self.visible();
        let rows: Vec<_> = visible
            .iter()
            .filter(|((t, k), _)| {
                *t == table
                    && match &lower {
                        Bound::Unbounded => true,
                        Bound::Included(v) => k >= v,
                        Bound::Excluded(v) => k > v,
                    }
                    && match &upper {
                        Bound::Unbounded => true,
                        Bound::Included(v) => k <= v,
                        Bound::Excluded(v) => k < v,
                    }
            })
            .map(|((_, k), v)| Row {
                key: k.clone(),
                value: v.clone(),
                commit_time: CommitTime::ZERO,
            })
            .collect();
        Ok(if reverse {
            rows.into_iter().rev().take(limit).collect()
        } else {
            rows.into_iter().take(limit).collect()
        })
    }
    fn commit(self: Box<Self>) -> Result<()> {
        let mut state = self.model.state.lock().unwrap();
        state.calls.push("commit");
        if state.version != self.version {
            return Err(Error::new(ErrorKind::Busy, "model conflict"));
        }
        if self.plain {
            assert!(!self.changed && self.snapshot.is_none());
        }
        if self.changed {
            state.version += 1;
            state.rows = self.rows;
            let version = state.version;
            let rows = state.rows.clone();
            state.history.insert(version, rows);
        }
        if !self.plain {
            state.outcomes.insert(self.id, Outcome::Commit);
        }
        if self.model.unknown_commit.swap(false, Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::UnknownCommit, "lost acknowledgement")
                .with_transaction(self.id));
        }
        Ok(())
    }
    fn commit_with_sync(self: Box<Self>, sync: bool) -> Result<()> {
        let model = self.model.clone();
        self.commit()?;
        if sync {
            model.sync_wal()?;
        }
        Ok(())
    }
    fn rollback(self: Box<Self>) -> Result<()> {
        let mut state = self.model.state.lock().unwrap();
        state.calls.push("abort");
        if !self.plain {
            state.outcomes.insert(self.id, Outcome::Abort);
        }
        if self.model.unknown_abort.swap(false, Ordering::Relaxed) {
            return Err(
                Error::new(ErrorKind::UnknownCommit, "abort acknowledgement lost")
                    .with_transaction(self.id),
            );
        }
        Ok(())
    }
}
fn fixture() -> (Model, DB) {
    let model = Model::default();
    let db = DB::from_backend(Arc::new(model.clone())).unwrap();
    (model, db)
}
fn keys(iter: DBIterator<'_>) -> Vec<Vec<u8>> {
    iter.map(|r| r.unwrap().0.into_vec()).collect()
}

#[test]
fn crud_is_atomic_and_binary_with_read_your_writes() {
    let (_, db) = fixture();
    let tx = db.transaction();
    tx.put(b"\0\xff", b"\0value").unwrap();
    tx.put(b"", b"").unwrap();
    assert_eq!(tx.get(b"\0\xff").unwrap(), Some(b"\0value".to_vec()));
    assert_eq!(db.get(b"\0\xff").unwrap(), None);
    tx.commit().unwrap();
    assert_eq!(db.get(b"").unwrap(), Some(Vec::new()));
    db.delete(b"missing").unwrap();
    db.delete(b"\0\xff").unwrap();
    assert_eq!(db.get(b"\0\xff").unwrap(), None);
}
#[test]
fn rollback_drop_and_reuse_do_not_publish() {
    let (model, db) = fixture();
    {
        let tx = db.transaction();
        tx.put(b"drop", b"x").unwrap();
    }
    let tx = db.transaction();
    tx.put(b"rollback", b"x").unwrap();
    let first = tx.transaction_id();
    tx.rollback().unwrap();
    tx.put(b"committed", b"yes").unwrap();
    assert_ne!(tx.transaction_id(), first);
    tx.commit().unwrap();
    assert_eq!(model.state.lock().unwrap().rows.len(), 1);
    assert_eq!(
        model.state.lock().unwrap().calls,
        ["begin", "abort", "begin", "abort", "begin", "commit"]
    );
}
#[test]
fn ignored_operation_error_poison_and_rollback_recovery() {
    let (_, db) = fixture();
    let tx = db.transaction();
    tx.put(b"before", b"x").unwrap();
    assert!(tx.put(vec![0; MAX_KEY + 1], b"x").is_err());
    assert!(tx.put(b"after", b"x").is_err());
    assert!(tx.commit().is_err());
    assert_eq!(db.get(b"before").unwrap(), None);
    let tx = db.transaction();
    assert!(tx.put(b"big", vec![0; MAX_VALUE + 1]).is_err());
    tx.rollback().unwrap();
    tx.put(b"valid", b"yes").unwrap();
    tx.commit().unwrap();
}
#[test]
fn column_family_handles_cannot_cross_databases_or_batches() {
    let (model, db) = fixture();
    let (_, foreign) = fixture();
    let cf = db.cf_handle("other").unwrap();
    db.put_cf(cf, b"key", b"other").unwrap();
    assert_eq!(db.get(b"key").unwrap(), None);
    assert_eq!(db.get_cf(cf, b"key").unwrap(), Some(b"other".to_vec()));
    let mut batch = WriteBatch::default();
    batch.put(b"first", b"x");
    batch.put_cf(foreign.cf_handle("other").unwrap(), b"key", b"foreign");
    let before = model.sequence.load(Ordering::Relaxed);
    assert_eq!(
        db.write(batch).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(model.sequence.load(Ordering::Relaxed), before);
}
#[test]
fn batch_cross_family_order_and_atomic_failure() {
    let (_, db) = fixture();
    let cf = db.cf_handle("other").unwrap();
    let mut batch = WriteBatch::default();
    batch.put(b"key", b"first");
    batch.delete(b"key");
    batch.put(b"key", b"last");
    batch.put_cf(cf, b"key", b"other");
    assert_eq!(batch.len(), 4);
    db.write(batch).unwrap();
    assert_eq!(db.get(b"key").unwrap(), Some(b"last".to_vec()));
    assert_eq!(db.get_cf(cf, b"key").unwrap(), Some(b"other".to_vec()));
    let mut bad = WriteBatch::default();
    bad.put(b"key", b"uncommitted");
    bad.put(b"large", vec![0; MAX_VALUE + 1]);
    assert!(db.write(bad).is_err());
    assert_eq!(db.get(b"key").unwrap(), Some(b"last".to_vec()));
}
#[test]
fn sync_option_is_captured_per_transaction_and_per_batch() {
    let (model, db) = fixture();
    db.put(b"default", b"v").unwrap();
    let mut write = WriteOptions::default();
    write.set_sync(true);
    let tx = db.transaction_opt(&write, &Default::default());
    write.set_sync(false);
    tx.put(b"tx", b"v").unwrap();
    tx.commit().unwrap();
    db.delete_opt(b"default", &write).unwrap();
    write.set_sync(true);
    let mut batch = WriteBatch::default();
    batch.put(b"first", b"one");
    batch.put(b"second", b"two");
    db.write_opt(batch, &write).unwrap();
    db.write_opt(WriteBatch::default(), &write).unwrap();
    assert_eq!(
        model.state.lock().unwrap().calls,
        [
            "begin", "commit", "begin", "commit", "sync", "begin", "commit", "begin", "commit",
            "sync", "sync"
        ]
    );
}

#[test]
fn unsupported_options_fail_before_backend_and_survive_rollback() {
    let (model, db) = fixture();
    let mut write = WriteOptions::default();
    write.disable_wal(true);
    assert_eq!(
        db.put_opt(b"k", b"v", &write).unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    let mut options = OptimisticTransactionOptions::default();
    options.set_snapshot(true);
    let tx = db.transaction_opt(&WriteOptions::default(), &options);
    assert_eq!(tx.get(b"k").unwrap_err().kind(), ErrorKind::NotSupported);
    tx.rollback().unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::NotSupported);
    assert_eq!(model.sequence.load(Ordering::Relaxed), 0);
}
#[test]
fn iterator_seek_reverse_and_intersected_binary_bounds() {
    let (_, db) = fixture();
    for k in [b"".as_slice(), b"a", b"a\0", b"a\xff", b"b", b"\xff"] {
        db.put(k, k).unwrap();
    }
    assert_eq!(
        keys(db.iterator(IteratorMode::From(b"a\0", Direction::Forward))),
        [
            b"a\0".to_vec(),
            b"a\xff".to_vec(),
            b"b".to_vec(),
            b"\xff".to_vec()
        ]
    );
    let mut read = ReadOptions::default();
    read.set_iterate_lower_bound(b"a".to_vec());
    read.set_iterate_upper_bound(b"b".to_vec());
    assert_eq!(
        keys(db.iterator_opt(IteratorMode::From(b"b", Direction::Reverse), read.clone())),
        [b"a\xff".to_vec(), b"a\0".to_vec(), b"a".to_vec()]
    );
    assert!(keys(db.iterator_opt(IteratorMode::From(b"c", Direction::Forward), read)).is_empty());
    assert_eq!(
        keys(db.iterator(IteratorMode::End)).last(),
        Some(&Vec::new())
    );
}
#[test]
fn iterator_failure_is_an_error_and_poison_not_empty_success() {
    let (model, db) = fixture();
    let tx = db.transaction();
    tx.put(b"k", b"v").unwrap();
    model.fail_scan.store(true, Ordering::Relaxed);
    let mut it = tx.iterator(IteratorMode::Start);
    assert_eq!(it.next().unwrap().unwrap_err().kind(), ErrorKind::TryAgain);
    assert!(it.next().is_none());
    drop(it);
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::TryAgain);
    assert!(model.state.lock().unwrap().rows.is_empty());
}
#[test]
fn iterator_limit_rejects_truncation_and_large_values() {
    let (model, db) = fixture();
    for n in 0..=MAX_ITERATOR_ROWS {
        model
            .state
            .lock()
            .unwrap()
            .rows
            .insert((1, n.to_be_bytes().to_vec()), vec![]);
    }
    assert_eq!(
        db.iterator(IteratorMode::Start)
            .next()
            .unwrap()
            .unwrap_err()
            .kind(),
        ErrorKind::Incomplete
    );
    model.state.lock().unwrap().rows.clear();
    for n in 0..3u32 {
        model
            .state
            .lock()
            .unwrap()
            .rows
            .insert((1, n.to_be_bytes().to_vec()), vec![0; MAX_VALUE]);
    }
    assert_eq!(
        db.iterator(IteratorMode::Start)
            .next()
            .unwrap()
            .unwrap_err()
            .kind(),
        ErrorKind::Incomplete
    );
}
#[test]
fn unknown_commit_resolves_without_reexecution_and_drop_retains_id() {
    let (model, db) = fixture();
    model.unknown_commit.store(true, Ordering::Relaxed);
    let tx = db.transaction();
    tx.put(b"k", b"once").unwrap();
    let id = tx.transaction_id().unwrap();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(db.pending_transactions(), [id]);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(db.pending_transactions().is_empty());
    assert_eq!(model.sequence.load(Ordering::Relaxed), 1);
    model.unknown_abort.store(true, Ordering::Relaxed);
    let tx = db.transaction();
    tx.put(b"drop", b"discard").unwrap();
    let id = tx.transaction_id().unwrap();
    drop(tx);
    assert_eq!(db.pending_transactions(), [id]);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
    assert_eq!(model.state.lock().unwrap().rows.len(), 1);
}
#[test]
fn conflicts_are_exposed_without_hidden_retry() {
    let (model, db) = fixture();
    let tx = db.transaction();
    assert_eq!(tx.get_for_update(b"absent", true).unwrap(), None);
    db.put(b"absent", b"other").unwrap();
    tx.put(b"must-abort", b"x").unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(model.sequence.load(Ordering::Relaxed), 2);
    assert!(!model
        .state
        .lock()
        .unwrap()
        .rows
        .contains_key(&(1, b"must-abort".to_vec())));
}
#[test]
fn multiget_preserves_order_duplicates_and_missing() {
    let (_, db) = fixture();
    db.put(b"a", b"value").unwrap();
    assert_eq!(
        db.multi_get([b"a", b"b", b"a"]),
        [
            Ok(Some(b"value".to_vec())),
            Ok(None),
            Ok(Some(b"value".to_vec()))
        ]
    );
}

#[test]
fn an_interrupted_multiget_discards_the_whole_answer_and_recaptures_authority() {
    let (model, base) = fixture();
    base.put(b"a", b"old").unwrap();
    model.authority.store(7, Ordering::Release);
    let count = Arc::new(AtomicU64::new(0));
    let calls = count.clone();
    let writer = base.clone();
    let fault = model.clone();
    let db = base.with_transaction_admission(Arc::new(move |term| {
        let check = calls.fetch_add(1, Ordering::Relaxed);
        assert_eq!(term, Some(if check < 3 { 7 } else { 8 }));
        if check == 2 {
            fault.authority.store(8, Ordering::Release);
            writer.put(b"a", b"new").unwrap();
            writer.put(b"b", b"added").unwrap();
            fault.unknown_abort.store(true, Ordering::Release);
            return Err(Error::new(ErrorKind::TryAgain, "lost authority"));
        }
        Ok(())
    }));
    let mut iterated = 0;
    let keys = [b"a", b"b"].into_iter().inspect(|_| iterated += 1);
    assert_eq!(
        db.multi_get(keys),
        [Ok(Some(b"new".to_vec())), Ok(Some(b"added".to_vec()))]
    );
    assert_eq!(iterated, 2);
    assert_eq!(count.load(Ordering::Relaxed), 6);
    assert_eq!(model.state.lock().unwrap().outcomes.len(), 3);
    assert!(db.pending_transactions().is_empty());
}

#[test]
fn only_explicit_reads_keep_their_result_on_lost_delivery() {
    let (model, db) = fixture();
    model.unknown_commit.store(true, Ordering::Relaxed);
    assert_eq!(db.get(b"a").unwrap(), None);
    assert_eq!(model.sequence.load(Ordering::Relaxed), 2);
    assert!(db.pending_transactions().is_empty());
    assert!(model.state.lock().unwrap().outcomes.is_empty());
    let tx = db.transaction();
    assert_eq!(tx.get(b"a").unwrap(), None);
    let id = tx.transaction_id().unwrap();
    model.unknown_commit.store(true, Ordering::Relaxed);
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(db.pending_transactions(), [id]);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
}

#[test]
fn transaction_and_database_send_contract() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    send::<DB>();
    sync::<DB>();
    send::<Transaction<'_>>();
}

#[test]
fn uncertain_rollback_cannot_be_cleared_by_repeating_rollback() {
    let (model, db) = fixture();
    let tx = db.transaction();
    tx.put(b"key", b"discard").unwrap();
    let id = tx.transaction_id().unwrap();
    model.unknown_abort.store(true, Ordering::Relaxed);
    assert_eq!(tx.rollback().unwrap_err().kind(), ErrorKind::UnknownCommit);
    assert_eq!(tx.rollback().unwrap_err().kind(), ErrorKind::UnknownCommit);
    assert_eq!(
        tx.put(b"new", b"attempt").unwrap_err().kind(),
        ErrorKind::UnknownCommit
    );
    assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
    drop(tx);
    assert_eq!(model.sequence.load(Ordering::Relaxed), 1);
}

#[test]
fn snapshot_gets_cf_options_and_raw_seek_keep_earlier_versions() {
    let (model, db) = fixture();
    let cf = db.cf_handle("other").unwrap();
    db.put(b"", b"empty").unwrap();
    db.put(b"a\0", b"old").unwrap();
    db.put(b"z", b"last").unwrap();
    db.put_cf(cf, b"a\0", b"other-old").unwrap();
    let snapshot = db.snapshot();
    db.put(b"a\0", b"new").unwrap();
    db.delete(b"z").unwrap();
    db.put(b"new", b"insert").unwrap();
    db.delete_cf(cf, b"a\0").unwrap();
    assert_eq!(
        snapshot.get(b"a\0").unwrap().as_deref(),
        Some(b"old".as_slice())
    );
    assert_eq!(snapshot.get(b"new").unwrap(), None);
    assert_eq!(
        snapshot.get_cf(cf, b"a\0").unwrap().as_deref(),
        Some(b"other-old".as_slice())
    );
    assert_eq!(
        snapshot.multi_get([b"z".as_slice(), b"missing"]),
        vec![Ok(Some(b"last".to_vec())), Ok(None)]
    );
    let mut options = ReadOptions::default();
    options.set_snapshot(&snapshot);
    drop(snapshot);
    assert_eq!(
        db.get_opt(b"z", &options).unwrap().as_deref(),
        Some(b"last".as_slice())
    );
    let mut raw = db.raw_iterator_opt(options.clone());
    assert!(!raw.valid());
    raw.seek_to_last();
    assert_eq!(raw.key(), Some(b"z".as_slice()));
    raw.prev();
    assert_eq!(raw.item(), Some((b"a\0".as_slice(), b"old".as_slice())));
    raw.seek_for_prev(b"b");
    assert_eq!(raw.key(), Some(b"a\0".as_slice()));
    raw.seek(b"");
    assert_eq!(raw.key(), Some(b"".as_slice()));
    raw.next();
    raw.next();
    raw.next();
    assert!(!raw.valid());
    raw.status().unwrap();
    assert!(
        model
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| **c == "abort")
            .count()
            >= 5
    );
    let (_, foreign) = fixture();
    assert_eq!(
        foreign.get_opt(b"z", &options).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    let tx = db.transaction();
    assert_eq!(
        tx.get_opt(b"z", &options).unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    assert!(tx.commit().is_err());
}
#[test]
fn raw_snapshot_iterator_retains_errors_and_intersects_bounds() {
    let (model, db) = fixture();
    for k in [b"a", b"b", b"c"] {
        db.put(k, k).unwrap();
    }
    let snapshot = db.snapshot();
    let mut options = ReadOptions::default();
    options.set_iterate_lower_bound(b"b".to_vec());
    options.set_iterate_upper_bound(b"c".to_vec());
    let mut raw = snapshot.raw_iterator_opt(options);
    raw.seek_to_first();
    assert_eq!(raw.key(), Some(b"b".as_slice()));
    raw.next();
    assert!(!raw.valid());
    raw.status().unwrap();
    model.fail_scan.store(true, Ordering::Relaxed);
    let mut raw = snapshot.raw_iterator();
    raw.seek_to_first();
    assert!(!raw.valid());
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::TryAgain);
}

#[test]
fn snapshot_admission_and_uncertain_cleanup_errors_are_preserved() {
    let (model, db) = fixture();
    model.fail_snapshot.store(true, Ordering::Relaxed);
    let failed = db.snapshot();
    model.fail_snapshot.store(false, Ordering::Relaxed);
    assert_eq!(failed.timestamp().unwrap_err().kind(), ErrorKind::TryAgain);
    assert_eq!(failed.get(b"key").unwrap_err().kind(), ErrorKind::TryAgain);
    assert_eq!(
        failed.raw_iterator().status().unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert!(model.state.lock().unwrap().calls.is_empty());
    let snapshot = db.snapshot();
    model.unknown_abort.store(true, Ordering::Relaxed);
    let error = snapshot.get(b"key").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(db.pending_transactions(), [id]);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
    assert!(db.pending_transactions().is_empty());
    assert_eq!(snapshot.get(b"key").unwrap(), None);
}

#[test]
fn paged_raw_iterator_walks_large_ranges_and_preserves_page_errors() {
    let (model, db) = fixture();
    let mut batch = WriteBatch::default();
    for n in 0u32..10_000 {
        batch.put(n.to_be_bytes(), n.to_be_bytes());
    }
    db.write(batch).unwrap();
    let calls = model.state.lock().unwrap().calls.len();
    let mut raw = db.raw_iterator();
    assert_eq!(
        model.state.lock().unwrap().calls.len(),
        calls,
        "creation holds no lane"
    );
    raw.seek_to_first();
    for n in 0u32..10_000 {
        assert_eq!(raw.key(), Some(n.to_be_bytes().as_slice()));
        raw.next();
    }
    assert!(!raw.valid());
    raw.status().unwrap();
    raw.seek_for_prev(10_000u32.to_be_bytes());
    for n in (0u32..10_000).rev() {
        assert_eq!(raw.key(), Some(n.to_be_bytes().as_slice()));
        raw.prev();
    }
    raw.status().unwrap();
    raw.seek(63u32.to_be_bytes());
    raw.prev();
    assert_eq!(raw.key(), Some(62u32.to_be_bytes().as_slice()));
    raw.next();
    assert_eq!(raw.key(), Some(63u32.to_be_bytes().as_slice()));
    raw.seek_to_first();
    model.fail_scan.store(true, Ordering::Relaxed);
    for _ in 0..64 {
        raw.next();
    }
    assert!(!raw.valid());
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::TryAgain);
    raw.seek_to_first();
    assert_eq!(raw.status().unwrap_err().kind(), ErrorKind::TryAgain);
}

#[test]
fn application_admission_uses_captured_term_and_keeps_cleanup() {
    let model = Model::default();
    model.authority.store(7, Ordering::Release);
    let base = DB::from_backend(Arc::new(model.clone())).unwrap();
    let prepared = Arc::new(AtomicU64::new(7));
    let ready = prepared.clone();
    let db = base.with_transaction_admission(Arc::new(move |term| {
        if term == Some(ready.load(Ordering::Acquire)) {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::TryAgain, "unrecovered term"))
        }
    }));
    db.put(b"key", b"old").unwrap();
    // An observation from term 7 cannot admit a new attempt in term 8.
    model.authority.store(8, Ordering::Release);
    assert_eq!(
        db.put(b"key", b"new").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(
        db.snapshot().get(b"key").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(base.get(b"key").unwrap(), Some(b"old".to_vec()));
    prepared.store(8, Ordering::Release);
    let tx = db.transaction();
    tx.put(b"key", b"staged").unwrap();
    prepared.store(0, Ordering::Release);
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::TryAgain);
    assert_eq!(base.get(b"key").unwrap(), Some(b"old".to_vec()));
    // Failed cleanup still keeps the identity shared by all views.
    model.unknown_abort.store(true, Ordering::Release);
    assert_eq!(
        db.snapshot().get(b"key").unwrap_err().kind(),
        ErrorKind::UnknownCommit
    );
    assert_eq!(db.pending_transactions(), base.pending_transactions());
    assert_eq!(base.pending_transactions().len(), 1);
}
