//! Staged deletes retain record incarnations across real transaction boundaries.
use super::*;
use std::time::{Duration, Instant};

struct Staged {
    record: RecordRef,
    document: Document,
    snapshot: u64,
}

struct Removal {
    record: RecordRef,
    document: Document,
    guard: super::find_modify::WriteGuard,
}

struct Batch {
    removals: Vec<Removal>,
    exhausted: bool,
}

pub(crate) struct DeleteCursor {
    ordering: crate::collation::Collation,
    original: Query,
    query: Query,
    generation: Option<[u8; 12]>,
    after: Option<Vec<u8>>,
    last: Option<Vec<u8>>,
    staged: Vec<Staged>,
    staged_bytes: usize,
    exhausted: bool,
    draining: bool,
    snapshot: u64,
    one: bool,
    yield_period: Option<Duration>,
    batch_period: Option<Duration>,
    planned: Option<crate::write_scan::Cursor>,
}

pub(crate) struct DeleteProgress {
    pub deleted: usize,
    pub done: bool,
}

impl DeleteCursor {
    pub fn new(mut query: Query, generation: Option<[u8; 12]>, one: bool) -> Result<Self> {
        // Both the scan and a later recheck use collection-query semantics.
        query.clear_expression_caches();
        let mut scan = query.clone();
        if scan.uses_expression() {
            scan.prepare_expression_constants(scan.identifier_bounds()?.is_some());
        }
        Ok(Self {
            ordering: crate::collation::current(),
            original: query,
            query: scan,
            generation,
            after: None,
            last: None,
            staged: Vec::new(),
            staged_bytes: 0,
            exhausted: false,
            draining: false,
            snapshot: 0,
            one,
            yield_period: Some(Duration::from_millis(10)),
            batch_period: Some(Duration::from_millis(5)),
            planned: None,
        })
    }

    pub fn with_plan(mut plan: crate::write_scan::Cursor, one: bool) -> Result<Self> {
        // Rechecks after yielding or retrying a write must preserve the exact
        // predicate selected by the scan, including clustered type brackets.
        let mut query = plan.take_delete_predicate();
        if plan.generation().is_none() {
            // Missing collections skip access planning but still validate
            // constant expressions when opening a delete cursor.
            query.optimize()?;
        }
        let mut cursor = Self::new(query, plan.generation(), one)?;
        cursor.planned = Some(plan);
        Ok(cursor)
    }

    /// Stage and recheck predicates on a read snapshot. The write transaction
    /// validates every selected record before deleting any of them. A changed
    /// batch is refetched without consuming the scan again. Discard this cursor
    /// after an error; its memory and spill progress are not transaction state.
    pub fn advance(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        database: &str,
        collection: &str,
    ) -> Result<DeleteProgress> {
        let _collation = self.ordering.enter();
        let mut batch =
            store.read_transaction(worker, |tx| self.prepare(tx, database, collection))?;
        loop {
            if batch.removals.is_empty() {
                return Ok(DeleteProgress {
                    deleted: 0,
                    done: batch.exhausted,
                });
            }
            if let Some(deleted) =
                store.transaction(worker, |tx| self.apply(tx, database, collection, &batch))?
            {
                return Ok(DeleteProgress {
                    deleted,
                    done: (self.one && deleted != 0) || batch.exhausted,
                });
            }
            batch.removals = store.read_transaction(worker, |tx| {
                self.refetch_batch(tx, database, collection, &batch)
            })?;
        }
    }

    fn refetch_batch(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        batch: &Batch,
    ) -> Result<Vec<Removal>> {
        self.validate(tx, database, collection)?;
        let mut removals = Vec::new();
        for previous in &batch.removals {
            let Some(document) = tx.refetch_for_deletion(&previous.record)? else {
                continue;
            };
            if !self.original.recheck_selected(&document)? {
                continue;
            }
            let guard = tx.write_guard(
                database,
                collection,
                Some(&document),
                Some(previous.record.clone()),
            )?;
            removals.push(Removal {
                record: previous.record.clone(),
                document,
                guard,
            });
        }
        Ok(removals)
    }

    fn validate(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Option<Collection>> {
        if let Some(plan) = &self.planned {
            plan.validate(tx, database, collection)?;
        }
        let metadata = tx.metadata(database, collection, false)?;
        if metadata.as_ref().map(|value| value.generation) != self.generation {
            return Err(Error::new(
                175,
                "QueryPlanKilled",
                "collection was dropped or renamed",
            ));
        }
        Ok(metadata)
    }

    fn apply(
        &self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        batch: &Batch,
    ) -> Result<Option<usize>> {
        // Erase entries with the catalog's ordering, independently of the
        // predicate used to select and recheck this batch.
        let _storage = crate::collation::Collation::default().enter();
        let metadata = self
            .validate(tx, database, collection)?
            .expect("selected collection");
        for removal in &batch.removals {
            if !tx.matches_write_guard(database, collection, &removal.guard)? {
                return Ok(None);
            }
        }
        for removal in &batch.removals {
            tx.erase_record(
                database,
                collection,
                &metadata,
                &removal.document,
                &removal.record.key,
            )?;
        }
        Ok(Some(batch.removals.len()))
    }

    #[cfg(test)]
    fn advance_in_transaction(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<DeleteProgress> {
        let batch = self.prepare(tx, database, collection)?;
        let deleted = if batch.removals.is_empty() {
            0
        } else {
            self.apply(tx, database, collection, &batch)?
                .expect("unchanged transaction")
        };
        Ok(DeleteProgress {
            deleted,
            done: (self.one && deleted != 0) || batch.exhausted,
        })
    }

    fn prepare(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Batch> {
        let started = Instant::now();
        self.snapshot = self.snapshot.wrapping_add(1);
        let metadata = self.validate(tx, database, collection)?;
        let Some(metadata) = metadata else {
            return Ok(Batch {
                removals: Vec::new(),
                exhausted: true,
            });
        };
        loop {
            if !self.draining && !self.exhausted {
                if let Some(plan) = &mut self.planned {
                    match plan.work(tx, database, collection)? {
                        crate::index_scan::Step::Advanced((record, document)) => {
                            self.staged_bytes += crate::codec::encode(&document)?.len() + 144;
                            self.staged.push(Staged {
                                record,
                                document,
                                snapshot: self.snapshot,
                            });
                        }
                        crate::index_scan::Step::NeedTime => (),
                        crate::index_scan::Step::Eof => self.exhausted = true,
                    }
                } else {
                    self.stage(tx, &metadata)?;
                }
                self.draining = self.exhausted
                    || self.staged.len() >= if self.one { 1 } else { 10 }
                    || self.staged_bytes >= 2 * 1024 * 1024;
            }
            // A stage which reaches a batch cap or EOF drains immediately.
            // Otherwise the executor can yield between staging and deleting.
            if self.draining {
                let removals = self.drain(tx, database, collection)?;
                self.draining = !self.staged.is_empty();
                if !self.draining {
                    self.staged_bytes = 0;
                }
                return Ok(Batch {
                    removals,
                    exhausted: self.exhausted && self.staged.is_empty(),
                });
            }
            if self
                .yield_period
                .is_some_and(|limit| started.elapsed() >= limit)
            {
                return Ok(Batch {
                    removals: Vec::new(),
                    exhausted: false,
                });
            }
        }
    }

    fn stage(&mut self, tx: &mut DocumentTransaction<'_>, metadata: &Collection) -> Result<()> {
        let candidate = if let Some(id) = self.query.point_id() {
            if self.after.is_some() {
                None
            } else {
                tx.lookup_record(metadata, id)?
            }
        } else {
            if self.after.is_none() {
                self.last = tx.sequence_end(metadata)?;
            }
            let (start, mut upper) = scan_range(&metadata.id, self.after.as_deref())?;
            if let Some(last) = &self.last {
                upper = exclusive_after(last);
                if start >= upper {
                    self.exhausted = true;
                    return Ok(());
                }
            }
            tx.inner.scan(tx.table, &start, Some(&upper), 1)?.pop()
        };
        let Some((key, bytes)) = candidate else {
            self.exhausted = true;
            return Ok(());
        };
        self.after = Some(key.clone());
        let size = bytes.len();
        let document = decode_document(bytes)?;
        if self.query.point_id().is_some() || self.query.matches(&document)? {
            self.staged.push(Staged {
                record: tx.write_reference(key)?,
                document,
                snapshot: self.snapshot,
            });
            self.staged_bytes += size + 144;
        }
        Ok(())
    }

    fn drain(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
    ) -> Result<Vec<Removal>> {
        let started = Instant::now();
        let mut removals = Vec::new();
        let mut processed = 0;
        let mut oplog_bytes = 256usize;
        // Drain the most recently staged records first, as the reference does.
        while let Some(staged) = self.staged.last() {
            let refreshed;
            let document = if staged.snapshot == self.snapshot {
                &staged.document
            } else {
                refreshed = tx.refetch_for_deletion(&staged.record)?;
                let Some(document) = refreshed.as_ref() else {
                    self.staged.pop();
                    processed += 1;
                    continue;
                };
                if !self.original.recheck_selected(document)? {
                    self.staged.pop();
                    processed += 1;
                    continue;
                }
                document
            };
            let id = document.get("_id").expect("stored identifier");
            let id_bytes = crate::codec::encode(&doc! {"_id": id.clone()})?.len() - 5;
            oplog_bytes = oplog_bytes.saturating_add(256 + id_bytes);
            if oplog_bytes > MAX_BSON_BYTES && processed != 0 {
                break;
            }
            let guard = tx.write_guard(
                database,
                collection,
                Some(document),
                Some(staged.record.clone()),
            )?;
            removals.push(Removal {
                record: staged.record.clone(),
                document: document.clone(),
                guard,
            });
            self.staged.pop();
            processed += 1;
            if self
                .batch_period
                .is_some_and(|limit| started.elapsed() >= limit)
            {
                break;
            }
        }
        Ok(removals)
    }
}

impl DocumentTransaction<'_> {
    // A batch can already contain writes when it fetches another record.
    // The read-only cursor helpers reject that state and cannot be used here.
    pub(super) fn write_reference(&mut self, key: Vec<u8>) -> Result<RecordRef> {
        let generation = self
            .inner
            .get(self.table, &record_generation_key(&key)?)?
            .map(|value| {
                value
                    .try_into()
                    .map_err(|_| Error::new(1, "InternalError", "invalid document incarnation"))
            })
            .transpose()?;
        Ok(RecordRef { key, generation })
    }

    fn refetch_for_deletion(&mut self, reference: &RecordRef) -> Result<Option<Document>> {
        if self.write_reference(reference.key.clone())?.generation != reference.generation {
            return Ok(None);
        }
        self.inner
            .get(self.table, &reference.key)?
            .map(decode_document)
            .transpose()
    }
}

#[cfg(test)]
impl DocumentTransaction<'_> {
    pub(crate) fn delete_next(
        &mut self,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        after: Option<&[u8]>,
        query: &Query,
    ) -> Result<Option<Vec<u8>>> {
        let mut cursor = DeleteCursor::new(query.clone(), generation, true)?;
        cursor.after = after.map(Vec::from);
        cursor.yield_period = None;
        let progress = cursor.advance_in_transaction(self, database, collection)?;
        Ok((progress.deleted != 0).then_some(cursor.after).flatten())
    }

    /// Existing storage invariants use one deterministic batch per transaction.
    /// Yield and partial-drain behavior has separate interleaving tests below.
    pub(crate) fn delete_batch(
        &mut self,
        database: &str,
        collection: &str,
        generation: Option<[u8; 12]>,
        after: Option<&[u8]>,
        query: &Query,
    ) -> Result<DeletedBatch> {
        let mut cursor = DeleteCursor::new(query.clone(), generation, false)?;
        cursor.after = after.map(Vec::from);
        cursor.yield_period = None;
        cursor.batch_period = None;
        let progress = cursor.advance_in_transaction(self, database, collection)?;
        Ok(DeletedBatch {
            after: cursor.after,
            count: progress.deleted,
            exhausted: progress.done,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_delete_batch_retries_changed_rows_without_partial_deletion() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id, "a": 1}));
        let mut cursor = fixture.cursor(doc! {"a": 1}, false);
        cursor.yield_period = None;
        let mut batch = fixture
            .store
            .read_transaction(&mut fixture.worker, |tx| cursor.prepare(tx, "test", "rows"))
            .unwrap();
        assert_eq!(batch.removals.len(), 3);
        fixture.update(0, doc! {"a": 0});
        fixture
            .store
            .transaction(&mut fixture.worker, |tx| {
                tx.delete("test", "rows", &1.into())?;
                tx.insert("test", "rows", &doc! {"_id": 1, "a": 1, "new": true})?;
                Ok(())
            })
            .unwrap();
        let before = fixture.position();
        assert_eq!(
            fixture
                .store
                .transaction(&mut fixture.worker, |tx| cursor
                    .apply(tx, "test", "rows", &batch))
                .unwrap(),
            None
        );
        assert_eq!(fixture.position(), before);
        assert_eq!(
            fixture.rows().len(),
            3,
            "no deletion before all guards validate"
        );
        batch.removals = fixture
            .store
            .read_transaction(&mut fixture.worker, |tx| {
                cursor.refetch_batch(tx, "test", "rows", &batch)
            })
            .unwrap();
        assert_eq!(batch.removals.len(), 1);
        assert_eq!(
            fixture
                .store
                .transaction(&mut fixture.worker, |tx| cursor
                    .apply(tx, "test", "rows", &batch))
                .unwrap(),
            Some(1)
        );
        assert!(batch.exhausted);
        assert_eq!(
            fixture.rows(),
            vec![
                doc! {"_id": 0, "a": 0},
                doc! {"_id": 1, "a": 1, "new": true}
            ]
        );
    }

    #[test]
    fn changed_delete_batch_predicate_failure_preserves_every_row() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id, "a": 1}));
        let mut cursor =
            fixture.cursor(doc! {"$expr": {"$eq": [{"$divide": [1, "$a"]}, 1]}}, false);
        cursor.yield_period = None;
        let batch = fixture
            .store
            .read_transaction(&mut fixture.worker, |tx| cursor.prepare(tx, "test", "rows"))
            .unwrap();
        fixture.update(0, doc! {"a": 0});
        assert_eq!(
            fixture
                .store
                .transaction(&mut fixture.worker, |tx| cursor
                    .apply(tx, "test", "rows", &batch))
                .unwrap(),
            None
        );
        let before = fixture.position();
        assert!(fixture
            .store
            .read_transaction(&mut fixture.worker, |tx| cursor
                .refetch_batch(tx, "test", "rows", &batch))
            .is_err());
        assert_eq!(fixture.position(), before);
        assert_eq!(fixture.rows().len(), 3);
    }

    struct Fixture {
        worker: Worker,
        store: Arc<Store>,
        _directory: tempfile::TempDir,
    }

    impl Fixture {
        fn new(rows: impl IntoIterator<Item = Document>) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    for row in rows {
                        tx.insert("test", "rows", &row)?;
                    }
                    Ok(())
                })
                .unwrap();
            Self {
                worker,
                store,
                _directory: directory,
            }
        }

        fn cursor(&mut self, predicate: Document, one: bool) -> DeleteCursor {
            let generation = self
                .store
                .transaction(&mut self.worker, |tx| {
                    tx.collection_generation("test", "rows")
                })
                .unwrap();
            let mut query =
                Query::parse_unoptimized(&predicate, &self.store.expression_context().for_query())
                    .unwrap();
            query.optimize().unwrap();
            let mut cursor = DeleteCursor::new(query, generation, one).unwrap();
            // Force actual transaction boundaries without timing assumptions.
            cursor.yield_period = Some(Duration::ZERO);
            cursor.batch_period = None;
            cursor
        }

        fn advance(&mut self, cursor: &mut DeleteCursor) -> Result<DeleteProgress> {
            cursor.advance(&self.store, &mut self.worker, "test", "rows")
        }

        fn update(&mut self, id: i32, fields: Document) {
            self.store
                .transaction(&mut self.worker, |tx| {
                    let update = Update::parse(&Bson::Document(doc! {"$set": fields}), false, &[])?;
                    tx.update_next(
                        "test",
                        "rows",
                        None,
                        &Query::parse(&doc! {"_id": id})?,
                        &update,
                        false,
                    )?;
                    Ok(())
                })
                .unwrap();
        }

        fn rows(&mut self) -> Vec<Document> {
            self.store
                .transaction(&mut self.worker, |tx| tx.scan("test", "rows", None, 100))
                .unwrap()
                .into_iter()
                .map(|(_, row)| row)
                .collect()
        }

        fn position(&self) -> u64 {
            self.store.database.applied().unwrap().index
        }
    }

    #[test]
    fn planned_delete_rechecks_original_expression_memory_after_yield() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        // A scan can reuse a compact constant. Evaluating the original
        // predicate after a yield exceeds the 100 MiB expression budget.
        let predicate = doc! {"$expr":{"$isArray":{"$map":{
            "input":{"$range":[0,"$n"]},"in":{"a":1}
        }}}};
        let query =
            Query::parse_unoptimized(&predicate, &store.expression_context().for_query()).unwrap();
        let plan = store
            .transaction(&mut worker, |tx| {
                tx.insert("test", "rows", &doc! {"_id":0,"n":450_000})?;
                crate::write_scan::Cursor::new(
                    tx,
                    "test",
                    "rows",
                    query,
                    &crate::hint::Hint::None,
                    false,
                    None,
                )
            })
            .unwrap();
        let mut cursor = DeleteCursor::with_plan(plan, false).unwrap();
        cursor.yield_period = Some(Duration::ZERO);
        let first = cursor.advance(&store, &mut worker, "test", "rows").unwrap();
        assert_eq!(first.deleted, 0);
        assert!(!first.done);
        assert_eq!(cursor.staged.len(), 1);
        let error = cursor
            .advance(&store, &mut worker, "test", "rows")
            .err()
            .expect("memory error after yielding");
        assert_eq!(error.code, 146);
        let survivor = store
            .read_transaction(&mut worker, |tx| tx.get("test", "rows", &Bson::Int32(0)))
            .unwrap();
        assert!(survivor.is_some());
    }

    #[test]
    fn yielded_clustered_deletes_keep_the_selected_record_bounds() {
        use crate::{
            document::{Context, Engine},
            hint::Hint,
            write_scan,
        };
        let store = Store::in_memory().unwrap();
        let mut cx = Context::new(Engine::new(Arc::clone(&store))).unwrap();
        let created = cx.execute(
            &doc! {"create":"rows","clusteredIndex":{"key":{"_id":1},
            "name":"tenant","unique":true},"$db":"test"},
            1,
        );
        assert_eq!(created.get_f64("ok"), Ok(1.0), "{created:?}");
        drop(cx);
        let mut worker = store.attach_worker().unwrap();
        let predicate = doc! {"_id":{"$lt":f64::INFINITY}};
        let query = Query::parse(&predicate).unwrap();
        let hint = Hint::Index("tenant".into());
        let plan = store
            .transaction(&mut worker, |tx| {
                for id in [f64::NAN, 1.0, f64::INFINITY] {
                    tx.insert("test", "rows", &doc! {"_id":id})?;
                }
                write_scan::Cursor::new(tx, "test", "rows", query.clone(), &hint, false, None)
            })
            .unwrap();
        let mut cursor = DeleteCursor::with_plan(plan, false).unwrap();
        cursor.yield_period = Some(Duration::ZERO);
        cursor.batch_period = None;
        let mut deleted = 0;
        let mut yielded = false;
        loop {
            let progress = cursor.advance(&store, &mut worker, "test", "rows").unwrap();
            yielded |= !cursor.staged.is_empty() && !progress.done;
            deleted += progress.deleted;
            if progress.done {
                break;
            }
        }
        assert!(yielded);
        assert_eq!(deleted, 2);
        let rows = store
            .read_transaction(&mut worker, |tx| tx.scan("test", "rows", None, 100))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.get_f64("_id"), Ok(f64::INFINITY));
    }

    #[test]
    fn yielded_deletes_preserve_expression_errors_after_a_row_changes() {
        let mut fixture = Fixture::new([doc! {"_id":0,"v":[9],"den":1}]);
        let mut cursor = fixture.cursor(
            doc! {"$expr":{"$setEquals":["$v",[{"$divide":[9,"$den"]}],[9]]}},
            false,
        );
        let staged = fixture.advance(&mut cursor).unwrap();
        assert_eq!(staged.deleted, 0);
        assert!(!staged.done);
        fixture.update(0, doc! {"v":[1],"den":0});
        let before = fixture.position();
        let error = fixture
            .advance(&mut cursor)
            .err()
            .expect("rechecked division error");
        assert_eq!(error.code, 2);
        assert_eq!(fixture.position(), before);
        assert_eq!(fixture.rows(), vec![doc! {"_id":0,"v":[1],"den":0}]);
    }

    #[test]
    fn yielded_deletes_recheck_updates_and_skip_recreated_records() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id, "a": 1}));
        let mut cursor = fixture.cursor(doc! {"a": 1}, false);
        for id in 0..3 {
            let before = fixture.position();
            let progress = fixture.advance(&mut cursor).unwrap();
            assert_eq!(progress.deleted, 0);
            assert!(!progress.done);
            assert_eq!(fixture.position(), before);
            match id {
                0 => fixture.update(id, doc! {"a": 0}),
                1 => fixture.update(id, doc! {"changed": true}),
                _ => fixture
                    .store
                    .transaction(&mut fixture.worker, |tx| {
                        assert!(tx.delete("test", "rows", &Bson::Int32(id))?);
                        tx.insert("test", "rows", &doc! {"_id": id, "a": 1, "new": true})?;
                        Ok(())
                    })
                    .unwrap(),
            }
        }
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 1);
        assert!(progress.done);
        assert_eq!(
            fixture.rows(),
            vec![
                doc! {"_id": 0, "a": 0},
                doc! {"_id": 2, "a": 1, "new": true}
            ]
        );
    }

    #[test]
    fn recheck_error_rolls_back_earlier_writes_in_the_same_batch() {
        let mut fixture = Fixture::new((0..2).map(|id| doc! {"_id": id, "n": 1}));
        let mut cursor = fixture.cursor(doc! {"$expr": {"$divide": [1, "$n"]}}, false);
        for _ in 0..2 {
            assert_eq!(fixture.advance(&mut cursor).unwrap().deleted, 0);
        }
        fixture.update(0, doc! {"n": 0});
        let before = fixture.position();
        let error = fixture.advance(&mut cursor).err().unwrap();
        assert_eq!(error.code, 2);
        assert_eq!(fixture.position(), before);
        assert_eq!(
            fixture.rows(),
            vec![doc! {"_id": 0, "n": 0}, doc! {"_id": 1, "n": 1}]
        );
    }

    #[test]
    fn partial_drains_commit_in_reverse_order_and_recheck_the_remainder() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id, "a": 1}));
        let mut cursor = fixture.cursor(doc! {"a": 1}, false);
        cursor.yield_period = None;
        // A private zero-duration budget ends each batch after its first write.
        cursor.batch_period = Some(Duration::ZERO);
        let before = fixture.position();
        let first = fixture.advance(&mut cursor).unwrap();
        assert_eq!(first.deleted, 1);
        assert!(!first.done);
        assert_eq!(fixture.position(), before + 1);
        assert_eq!(
            fixture.rows(),
            vec![doc! {"_id": 0, "a": 1}, doc! {"_id": 1, "a": 1}]
        );
        fixture.update(1, doc! {"a": 0});
        let second = fixture.advance(&mut cursor).unwrap();
        assert_eq!(second.deleted, 1);
        assert!(second.done);
        assert_eq!(fixture.rows(), vec![doc! {"_id": 1, "a": 0}]);
    }

    #[test]
    fn reaching_the_document_cap_drains_before_another_yield() {
        let mut fixture = Fixture::new((0..10).map(|id| doc! {"_id": id}));
        let mut cursor = fixture.cursor(doc! {}, false);
        let before = fixture.position();
        for _ in 0..9 {
            let progress = fixture.advance(&mut cursor).unwrap();
            assert_eq!(progress.deleted, 0);
            assert!(!progress.done);
            assert_eq!(fixture.position(), before);
        }
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 10);
        assert!(!progress.done);
        assert_eq!(fixture.position(), before + 1);
        assert!(fixture.rows().is_empty());
        assert!(fixture.advance(&mut cursor).unwrap().done);
    }

    #[test]
    fn reaching_the_byte_cap_drains_in_the_staging_transaction() {
        let mut fixture = Fixture::new([doc! {"_id": 0, "padding": "x".repeat(2 * 1024 * 1024)}]);
        let mut cursor = fixture.cursor(doc! {}, false);
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 1);
        assert!(!progress.done);
        assert!(fixture.rows().is_empty());
        assert!(fixture.advance(&mut cursor).unwrap().done);
    }

    #[test]
    fn single_delete_yields_while_scanning_but_deletes_a_match_immediately() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id, "a": id}));
        let mut cursor = fixture.cursor(doc! {"a": {"$gte": 1}}, true);
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 0);
        assert!(!progress.done);
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 1);
        assert!(progress.done);
        assert_eq!(
            fixture.rows(),
            vec![doc! {"_id": 0, "a": 0}, doc! {"_id": 2, "a": 2}]
        );
    }

    #[test]
    fn nonmatching_scans_make_progress_without_publishing_writes() {
        let mut fixture = Fixture::new((0..3).map(|id| doc! {"_id": id}));
        let mut cursor = fixture.cursor(doc! {"a": 1}, false);
        let before = fixture.position();
        for _ in 0..3 {
            let progress = fixture.advance(&mut cursor).unwrap();
            assert_eq!(progress.deleted, 0);
            assert!(!progress.done);
        }
        let progress = fixture.advance(&mut cursor).unwrap();
        assert_eq!(progress.deleted, 0);
        assert!(progress.done);
        assert_eq!(fixture.position(), before);
        assert_eq!(fixture.rows().len(), 3);
    }

    #[test]
    fn staged_deletes_reject_dropped_recreated_or_renamed_collections() {
        for change in 0..3 {
            let mut fixture = Fixture::new([doc! {"_id": 0}]);
            let mut cursor = fixture.cursor(doc! {}, false);
            assert_eq!(fixture.advance(&mut cursor).unwrap().deleted, 0);
            fixture
                .store
                .transaction(&mut fixture.worker, |tx| {
                    if change == 2 {
                        tx.rename_collection(("test", "rows"), ("test", "moved"), false)?;
                    } else {
                        tx.drop_collection("test", "rows")?;
                        if change == 1 {
                            tx.insert("test", "rows", &doc! {"_id": 0, "new": true})?;
                        }
                    }
                    Ok(())
                })
                .unwrap();
            let before = fixture.position();
            assert_eq!(fixture.advance(&mut cursor).err().unwrap().code, 175);
            assert_eq!(fixture.position(), before);
            if change == 1 {
                assert_eq!(fixture.rows(), vec![doc! {"_id": 0, "new": true}]);
            } else if change == 2 {
                let row = fixture
                    .store
                    .transaction(&mut fixture.worker, |tx| {
                        tx.get("test", "moved", &Bson::Int32(0))
                    })
                    .unwrap();
                assert_eq!(row, Some(doc! {"_id": 0}));
            }
        }
    }
}
