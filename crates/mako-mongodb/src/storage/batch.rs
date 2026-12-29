//! Atomic publication across a sequence of document operations.
//! The session retains a snapshot, document claims and deferred effects.
//! No native transaction or gate guard lives across requests.
use super::*;

// A natural RecordId can be allocated independently by two snapshots. Use
// the primary index identity and its canonical comparison key instead.
pub(super) type DocumentKey = ([u8; 12], Vec<u8>);
pub(super) type ClaimTable = Mutex<BTreeSet<Arc<DocumentKey>>>;

struct Claims {
    table: Arc<ClaimTable>,
    owned: BTreeSet<Arc<DocumentKey>>,
}

impl Claims {
    fn reserve(&mut self, keys: &mut Vec<DocumentKey>) -> Result<()> {
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if keys
            .iter()
            .any(|k| table.contains(k) && !self.owned.contains(k))
        {
            return Err(sto_rocksdb::Error::Conflict.into());
        }
        for key in keys.drain(..) {
            if !self.owned.contains(&key) {
                let key = Arc::new(key);
                table.insert(Arc::clone(&key));
                self.owned.insert(key);
            }
        }
        Ok(())
    }
}

// All exits drop the pending batch, including statement errors, expiry,
// interrupted sessions and failed commits. Hold no participant references.
impl Drop for Claims {
    fn drop(&mut self) {
        let mut table = self.table.lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.owned {
            table.remove(key);
        }
    }
}

pub(crate) struct Pending {
    pub(crate) number: Option<i64>,
    pub(super) unclaimed: Vec<DocumentKey>,
    claims: Option<Claims>,
    pub(super) reservation: Option<record_sequence::Reservation>,
    pub(super) point: Option<history::Point>,
    pub(super) view: backend::View,
    pub(super) entries: Vec<Document>,
    pub(super) images: Vec<(usize, Document)>,
    pub(super) cache_invalidations: Vec<crate::plan_cache::Invalidation>,
    pub(super) capped_changes: BTreeSet<[u8; 12]>,
    pub(super) index_changes: Vec<index_stats::Change>,
    pub(super) database_changes: BTreeMap<String, bool>,
    pub(super) buckets: Vec<(String, String, timeseries_insert::InsertResult)>,
}

impl Pending {
    pub(super) fn new(view: backend::View) -> Box<Self> {
        Box::new(Self {
            number: None,
            unclaimed: Vec::new(),
            claims: None,
            reservation: None,
            point: None,
            view,
            entries: Vec::new(),
            images: Vec::new(),
            cache_invalidations: Vec::new(),
            capped_changes: BTreeSet::new(),
            index_changes: Vec::new(),
            database_changes: BTreeMap::new(),
            buckets: Vec::new(),
        })
    }
    pub(crate) fn changed(&self) -> bool {
        self.view
            .writes
            .keys()
            .any(|key| matches!(key.first(), Some(0 | 1 | 3 | 14 | 15)))
    }

    pub(crate) fn commit_report(&self, concern: Document) -> Result<Document> {
        // MongoDB reports a per-operation estimate. The operation header
        // includes a reserved secondary object even when o2 is absent.
        let mut bytes = 0_i64;
        for event in &self.entries {
            let header = if event.contains_key("o2") { 272 } else { 276 };
            bytes += header + crate::codec::encode(event)?.len() as i64;
        }
        Ok(
            doc! {"operationCount":self.entries.len() as i64,"oplogOperationBytes":bytes,"writeConcern":concern},
        )
    }
}

impl Worker {
    pub(crate) fn transaction_number(&self) -> Option<i64> {
        self.1.as_ref().and_then(|pending| pending.number)
    }

    pub(crate) fn attach_batch(&mut self, pending: Box<Pending>) {
        assert!(self.1.is_none(), "cannot nest document batches");
        self.1 = Some(pending);
    }

    pub(crate) fn take_batch(&mut self) -> Box<Pending> {
        self.1.take().expect("document batch must be attached")
    }
}

impl DocumentTransaction<'_> {
    pub(super) fn note_document_write(&mut self, meta: &Collection, row: &Document) -> Result<()> {
        if let Some(keys) = &mut self.touched {
            let tree = Tree::primary(&mut self.inner, self.table, meta, false)?;
            let key = tree.identifier_key(row.get("_id").expect("stored document identifier"))?;
            keys.push((meta.identifier, key));
        }
        Ok(())
    }

    pub(crate) fn check_transaction_write(
        &mut self,
        db: &str,
        coll: &str,
        kind: &str,
    ) -> Result<bool> {
        if self.logical_bucket(db, coll)?.is_some() {
            let verb = match kind {
                "insert" => "insert into",
                "delete" => "delete from",
                _ => "update",
            };
            return Err(Error::new(263,"OperationNotSupportedInTransaction",format!("time-series {kind} failed: {db}.{coll} :: caused by :: Cannot {verb} a time-series collection in a multi-document transaction: {db}.{coll}")));
        }
        Ok(self.catalog_entry(db, coll)?.is_some_and(|c| c.capped()))
    }

    pub(super) fn existed_before(&mut self, db: &str, coll: &str) -> Result<bool> {
        let key = catalog_key(db, coll)?;
        let Some(bytes) = self.inner.get_snapshot(self.table, &key)? else {
            return Ok(false);
        };
        let metadata = Collection::decode(&bytes)?;
        let epoch = self.inner.get_snapshot(self.table, &database_key(db)?)?;
        Ok(metadata.database_epoch.as_slice() == epoch.as_deref().unwrap_or(&[0; 12]))
    }
}

impl Store {
    pub(crate) fn begin_batch(&self, worker: &mut Worker) -> Result<Box<Pending>> {
        self.database.check_worker(worker)?;
        if worker.1.is_some() {
            return Err(Error::new(1, "InternalError", "nested document batch"));
        }
        let _gate = self.lock_catalog()?;
        let mut tx = worker.begin_snapshot_read()?;
        let view = backend::View::new(self.table, tx.capture_read_snapshot()?, tx.position());
        tx.complete_read_only()?;
        Ok(Pending::new(view))
    }

    // Check the write set against the current state under the publication
    // gate. Reads of unrelated documents are allowed to go stale under
    // snapshot isolation. Changes to catalog identities must never turn a
    // commit into writes to a dropped generation or an incomplete index.
    pub(super) fn check_batch(&self, worker: &mut Worker, pending: &Pending) -> Result<()> {
        let view = &pending.view;
        let mut tx = worker.begin_snapshot_read()?;
        tx.replace_read_snapshot(Some(view.snapshot.clone()))?;
        // A time-selected view can have been acquired at this very
        // position and still expose an older generation of every key.
        let historical = matches!(&view.snapshot, backend::ReadSnapshot::Rocks(snapshot) if snapshot.historical());
        if !view.writes.is_empty() && (historical || tx.position() != view.position) {
            for key in view.writes.keys().chain(&view.catalogs) {
                crate::session_cache::check_interrupt()?;
                // Each collection's revision is a publication stamp. Two
                // updates of different rows can share a starting revision.
                if key.first() == Some(&COLLECTION_REVISION_KIND) {
                    continue;
                }
                // The allocator has reserved a distinct generation. Only
                // the high water mark needs merging during publication.
                if pending.reservation.is_some() && key.as_slice() == record_sequence::KEY {
                    continue;
                }
                if key.first() == Some(&1) {
                    let generation = record_generation_key(key)?;
                    if tx.get(self.table, &generation)?
                        != tx.get_read_only(self.table, &generation)?
                    {
                        tx.rollback();
                        return Err(sto_rocksdb::Error::Conflict.into());
                    }
                }
                if tx.get(self.table, key)? != tx.get_read_only(self.table, key)? {
                    tx.rollback();
                    return Err(sto_rocksdb::Error::Conflict.into());
                }
            }
        }
        tx.complete_read_only()?;
        Ok(())
    }

    pub(crate) fn validate_batch(&self, worker: &mut Worker, pending: &mut Pending) -> Result<()> {
        self.database.check_worker(worker)?;
        let _gate = self.lock_catalog()?;
        self.check_batch(worker, pending)?;
        if !pending.unclaimed.is_empty() {
            let claims = pending.claims.get_or_insert_with(|| Claims {
                table: Arc::clone(&self.document_claims),
                owned: BTreeSet::new(),
            });
            claims.reserve(&mut pending.unclaimed)?;
        }
        Ok(())
    }

    pub(crate) fn commit_batch<T>(
        &self,
        worker: &mut Worker,
        pending: Box<Pending>,
        finish: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.database.check_worker(worker)?;
        if worker.1.is_some() {
            return Err(Error::new(
                1,
                "InternalError",
                "document batch still attached",
            ));
        }
        let mut gate = self.lock_gate()?;
        self.check_batch(worker, &pending)?;
        let pending = *pending;
        let buckets = pending.buckets;
        let result = self.transaction_under_gate(worker, &mut gate, move |tx| {
            for (key, value) in pending.view.writes {
                tx.publish_batch_key(&key, value.as_deref())?;
            }
            tx.cache_invalidations = pending.cache_invalidations;
            tx.journal.entries = pending.entries;
            tx.journal.images = pending.images;
            tx.capped_changes = pending.capped_changes;
            tx.index_changes = pending.index_changes;
            tx.database_changes = pending.database_changes;
            finish(tx)
        })?;
        if !buckets.is_empty() {
            let mut directory = self
                .open_buckets
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            for (db, name, mut batch) in buckets {
                directory.committed(&db, &name, &mut batch);
            }
        }
        Ok(result)
    }
}

impl DocumentTransaction<'_> {
    pub(super) fn publish_batch_key(&mut self, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        crate::session_cache::check_interrupt()?;
        match value {
            Some(value) if key == record_sequence::KEY => self.publish_sequence(value)?,
            Some(_) if key.first() == Some(&COLLECTION_REVISION_KIND) => {
                self.inner
                    .put(self.table, key, &self.inner.position().index.to_le_bytes())?
            }
            Some(value) => self.inner.put(self.table, key, value)?,
            None => self.inner.delete(self.table, key)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(test: impl Fn(&Arc<Store>, &mut Worker) -> Result<()>) {
        let dir = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(dir.path()).unwrap(),
        ] {
            let mut worker = store.attach_worker().unwrap();
            test(&store, &mut worker).unwrap();
        }
    }

    fn ids(store: &Store, w: &mut Worker) -> Result<Vec<i32>> {
        store.read_transaction(w, |t| {
            Ok(t.scan("db", "rows", None, 20)?
                .into_iter()
                .map(|(_, d)| d.get_i32("_id").unwrap())
                .collect())
        })
    }

    #[test]
    fn transactional_index_checks_use_the_original_and_private_catalog() {
        both(|store, worker| {
            let x = crate::index_spec::normalize(&doc! {"key":{"x":1},"name":"x_1"})?;
            let y = crate::index_spec::normalize(&doc! {"key":{"y":1},"name":"y_1"})?;
            let first = std::slice::from_ref(&x);
            let second = std::slice::from_ref(&y);
            store.transaction(worker, |tx| tx.create_collection("db", "prior"))?;
            store.create_indexes(worker, "db", "indexed", first)?;
            store.transaction(worker, |tx| tx.insert("db", "indexed", &doc! {"_id":1}))?;

            let mut pending = store.begin_batch(worker)?;
            pending.number = Some(1);
            worker.attach_batch(pending);
            let check = store.create_indexes(worker, "db", "indexed", first)?;
            assert_eq!(check.get_i32("numIndexesAfter"), Ok(2));
            for (coll, specs) in [("prior", first), ("indexed", &[x.clone(), y.clone()][..])] {
                let error = store.create_indexes(worker, "db", coll, specs).unwrap_err();
                assert_eq!(error.code, 263);
            }
            assert!(!worker.take_batch().changed());

            let mut pending = store.begin_batch(worker)?;
            pending.number = Some(2);
            worker.attach_batch(pending);
            store.transaction(worker, |tx| tx.create_collection("db", "new"))?;
            let built = store.create_indexes(worker, "db", "new", first)?;
            assert_eq!(built.get_bool("createdCollectionAutomatically"), Ok(false));
            store.transaction(worker, |tx| tx.insert("db", "new", &doc! {"_id":1}))?;
            store.create_indexes(worker, "db", "new", first)?;
            assert_eq!(
                store
                    .create_indexes(worker, "db", "new", second)
                    .unwrap_err()
                    .code,
                263
            );
            let implicit = store.create_indexes(worker, "db", "implicit", second)?;
            assert_eq!(
                implicit.get_bool("createdCollectionAutomatically"),
                Ok(true)
            );
            drop(worker.take_batch());
            store.read_transaction(worker, |tx| {
                assert!(tx.catalog_entry("db", "new")?.is_none());
                assert!(tx.catalog_entry("db", "implicit")?.is_none());
                assert_eq!(tx.catalog_entry("db", "indexed")?.unwrap().indexes.len(), 1);
                Ok(())
            })
        });
    }

    #[test]
    fn document_claims_follow_pending_batches_and_release_on_all_exits() {
        both(|store, w| {
            for name in ["a", "b"] {
                store.transaction(w, |tx| tx.insert("db", name, &doc! {"_id":0}))?;
            }
            let insert = |w: &mut Worker, coll: &str, id: Bson| -> Result<Box<Pending>> {
                let mut p = store.begin_batch(w)?;
                p.number = Some(1);
                w.attach_batch(p);
                store.transaction(w, |t| t.insert("db", coll, &doc! {"_id":id}))?;
                let mut p = w.take_batch();
                store.validate_batch(w, &mut p)?;
                Ok(p)
            };
            let a = insert(w, "a", 1.into())?;
            assert_eq!(insert(w, "a", 1_i64.into()).err().unwrap().code, 112);
            let b = insert(w, "b", 1.into())?;
            let other = insert(w, "a", 2.into())?;
            assert_eq!(store.document_claims.lock().unwrap().len(), 3);
            drop((b, other));
            w.attach_batch(a);
            store.transaction(w, |t| t.delete("db", "a", &1.into()))?;
            let mut a = w.take_batch();
            store.validate_batch(w, &mut a)?;
            assert_eq!(insert(w, "a", 1.into()).err().unwrap().code, 112);
            drop(a);
            let a = insert(w, "a", 1.into())?;
            let failure = store.commit_batch(w, a, |t| t.insert("db", "a", &doc! {"_id":0}));
            assert_eq!(failure.unwrap_err().code, 11000);
            let a = insert(w, "a", 1.into())?;
            store.commit_batch(w, a, |_| Ok(()))?;
            assert!(store.document_claims.lock().unwrap().is_empty());
            Ok(())
        });
    }

    #[test]
    fn publish_across_threads_and_abort_at_final_write() {
        both(|store, w| {
            let before = store.database.applied()?;
            let p = store.begin_batch(w)?;
            w.attach_batch(p);
            store.transaction(w, |t| t.insert("db", "rows", &doc! {"_id":1}))?;
            let failed = store.transaction(w, |t| {
                t.insert("db", "rows", &doc! {"_id":2})?;
                t.insert("db", "rows", &doc! {"_id":1})
            });
            assert_eq!(failed.unwrap_err().code, 11000);
            assert_eq!(ids(store, w)?, [1]);
            let p = w.take_batch();
            assert!(ids(store, w)?.is_empty());
            assert_eq!(store.database.applied()?, before);
            std::thread::scope(|s| {
                s.spawn(move || -> Result<()> {
                    let mut other = store.attach_worker()?;
                    other.attach_batch(p);
                    assert_eq!(ids(store, &mut other)?, [1]);
                    store.transaction(&mut other, |t| t.insert("db", "rows", &doc! {"_id":2}))?;
                    let p = other.take_batch();
                    store
                        .commit_batch(&mut other, p, |t| t.insert("db", "log", &doc! {"_id":1}))?;
                    Ok(())
                })
                .join()
                .unwrap()
            })?;
            assert_eq!(store.database.applied()?.index, before.index + 1);
            assert_eq!(ids(store, w)?, [1, 2]);
            let p = store.begin_batch(w)?;
            w.attach_batch(p);
            store.transaction(w, |t| t.insert("db", "rows", &doc! {"_id":3}))?;
            let p = w.take_batch();
            let failed = store.commit_batch(w, p, |t| t.insert("db", "log", &doc! {"_id":1}));
            assert_eq!(failed.unwrap_err().code, 11000);
            assert_eq!(store.database.applied()?.index, before.index + 1);
            assert_eq!(ids(store, w)?, [1, 2]);
            Ok(())
        });
    }

    #[test]
    fn snapshot_conflicts_and_catalog_replacement() {
        both(|store, w| {
            store.transaction(w, |t| t.insert("db", "rows", &doc! {"_id":1}))?;
            for drop in [false, true] {
                let p = store.begin_batch(w)?;
                w.attach_batch(p);
                let original = ids(store, w)?;
                store.transaction(w, |t| t.insert("db", "rows", &doc! {"_id":3}))?;
                let p = w.take_batch();
                store.transaction(w, |t| {
                    if drop {
                        t.drop_collection("db", "rows")?;
                    }
                    t.insert("db", "rows", &doc! {"_id":if drop{4}else{3}})
                })?;
                w.attach_batch(p);
                let mut expected = original;
                expected.push(3);
                assert_eq!(ids(store, w)?, expected);
                let p = w.take_batch();
                assert_eq!(store.commit_batch(w, p, |_| Ok(())).unwrap_err().code, 112);
                assert_eq!(ids(store, w)?, if drop { vec![4] } else { vec![1, 3] });
                if !drop {
                    store.transaction(w, |t| {
                        t.drop_collection("db", "rows")?;
                        t.insert("db", "rows", &doc! {"_id":1})
                    })?;
                }
            }
            Ok(())
        });
    }

    #[test]
    fn disjoint_updates_commit_and_reinserted_rows_conflict() {
        both(|store, w| {
            store.transaction(w, |t| {
                for id in [1, 2] {
                    t.insert("db", "rows", &doc! {"_id":id,"n":0})?;
                }
                Ok(())
            })?;
            let update = |w: &mut Worker, id: i32| -> Result<()> {
                store.transaction(w, |t| {
                    let old = t.get("db", "rows", &id.into())?.unwrap();
                    t.find_modify_selected(
                        "db",
                        "rows",
                        Some(old),
                        Some(crate::update::Applied {
                            log: crate::update::Log::Pipeline,
                            document: doc! {"_id":id,"n":1},
                            modified: true,
                        }),
                        false,
                        false,
                    )?;
                    Ok(())
                })
            };
            let p = store.begin_batch(w)?;
            w.attach_batch(p);
            update(w, 1)?;
            let p = w.take_batch();
            update(w, 2)?;
            store.commit_batch(w, p, |_| Ok(()))?;
            let p = store.begin_batch(w)?;
            w.attach_batch(p);
            for id in [1, 2] {
                assert_eq!(
                    store
                        .read_transaction(w, |t| t.get("db", "rows", &id.into()))?
                        .unwrap()["n"],
                    Bson::Int32(1)
                );
            }
            update(w, 1)?;
            let p = w.take_batch();
            store.transaction(w, |t| {
                t.delete("db", "rows", &1.into())?;
                t.insert("db", "rows", &doc! {"_id":1,"n":1})
            })?;
            assert_eq!(store.commit_batch(w, p, |_| Ok(())).unwrap_err().code, 112);
            Ok(())
        });
    }
    #[test]
    fn merge_ranges_both_directions_bounded_and_early_stop() {
        both(|store, w| {
            let table = store.table;
            store.transaction(w, |t| {
                for b in [2, 3, 5, 7, 9] {
                    t.inner.put(table, &[55, b], &[b])?;
                }
                Ok(())
            })?;
            let p = store.begin_batch(w)?;
            w.attach_batch(p);
            store.transaction(w, |t| {
                for b in [1, 3, 4, 7, 10] {
                    t.inner.put(table, &[55, b], &[b + 10])?;
                }
                t.inner.delete(table, &[55, 2])?;
                t.inner.delete(table, &[55, 5])?;
                Ok(())
            })?;
            store.transaction(w, |t| {
                t.inner.delete(table, &[55, 4])?;
                t.inner.put(table, &[55, 7], &[27])?;
                t.inner.insert(table, &[55, 5], &[25])?;
                t.inner.put(table, &[55, 8], &[28])?;
                let expected = [
                    (1, 11),
                    (3, 13),
                    (5, 25),
                    (7, 27),
                    (8, 28),
                    (9, 9),
                    (10, 20),
                ];
                for reverse in [false, true] {
                    for start in 0..=11 {
                        for end in start..=11 {
                            for limit in [1, 3, 10] {
                                let mut want = expected
                                    .iter()
                                    .copied()
                                    .filter(|(b, _)| *b >= start && *b < end)
                                    .collect::<Vec<_>>();
                                if reverse {
                                    want.reverse();
                                }
                                want.truncate(limit);
                                let mut got = Vec::new();
                                t.inner.visit_read_only(
                                    table,
                                    &[55, start],
                                    Some(&[55, end]),
                                    reverse,
                                    |k, v| {
                                        got.push((k[1], v[0]));
                                        got.len() < limit
                                    },
                                )?;
                                assert_eq!(got, want);
                            }
                        }
                    }
                }
                Ok(())
            })?;
            let p = w.take_batch();
            store.commit_batch(w, p, |_| Ok(()))?;
            Ok(())
        });
    }
}
