//! Capped collections store rows by the durable insertion sequence. The _id
//! tree resolves point lookups. Size accounting and evictions share the write
//! transaction with record, locator, generation and secondary index changes.
use super::*;

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid capped collection accounting")
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Usage {
    pub count: u64,
    pub bytes: u64,
}

impl Usage {
    fn decode(value: &[u8]) -> Result<Self> {
        let bytes: &[u8; 16] = value.try_into().map_err(|_| invalid())?;
        Ok(Self {
            count: u64::from_be_bytes(bytes[..8].try_into().unwrap()),
            bytes: u64::from_be_bytes(bytes[8..].try_into().unwrap()),
        })
    }
    fn save(&self, tx: &mut DocumentTransaction<'_>, id: &[u8; 12]) -> Result<()> {
        let key = identifier_index::prefix(CAPPED_USAGE_KIND, id);
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&self.count.to_be_bytes());
        bytes[8..].copy_from_slice(&self.bytes.to_be_bytes());
        tx.inner.put(tx.table, &key, &bytes)?;
        Ok(())
    }
    fn remove(&mut self, size: u64) -> Result<()> {
        self.count = self.count.checked_sub(1).ok_or_else(invalid)?;
        self.bytes = self.bytes.checked_sub(size).ok_or_else(invalid)?;
        Ok(())
    }
}

impl DocumentTransaction<'_> {
    pub(super) fn capped_usage(&mut self, id: &[u8; 12]) -> Result<Usage> {
        let key = identifier_index::prefix(CAPPED_USAGE_KIND, id);
        match self.inner.get(self.table, &key)? {
            Some(value) => Usage::decode(&value),
            None => Ok(Usage::default()),
        }
    }

    fn capped_key(&mut self, metadata: &Collection, id: &Bson) -> Result<Option<Vec<u8>>> {
        let bounds = crate::index_bounds::Bounds::point(crate::ordered_key::encode(id)?);
        let snapshot = self.inner.has_read_snapshot();
        let mut tree = Tree::new(&mut self.inner, self.table, metadata.identifier, snapshot);
        let Some((_, key)) = tree.first_reference(&bounds, None, false)? else {
            return Ok(None);
        };
        if key.len() != 25 || !key.starts_with(&document_key(&metadata.id, &[])) {
            return Err(invalid());
        }
        Ok(Some(key))
    }

    /// Keep a collection-local RecordId for capped scans. The generation
    /// stored alongside the document remains the global incarnation used
    /// by indexes. Legacy and converted records used the global sequence as
    /// their address, so start above all existing keys in that case.
    pub(super) fn capped_address(
        &mut self,
        id: &[u8; 12],
        generation: [u8; 12],
    ) -> Result<Vec<u8>> {
        let mut counter = identifier_index::prefix(CAPPED_USAGE_KIND, id);
        counter.push(b'R');
        let sequence = match self.inner.get(self.table, &counter)? {
            Some(bytes) => {
                let last: [u8; 12] = bytes.try_into().map_err(|_| invalid())?;
                super::record_sequence::successor(last)?
            }
            None if self.capped_usage(id)?.count != 0 => generation,
            None => super::record_sequence::successor([0; 12])?,
        };
        self.inner.put(self.table, &counter, &sequence)?;
        Ok(document_key(id, &sequence))
    }

    pub(crate) fn tail_info(
        &mut self,
        db: &str,
        coll: &str,
    ) -> Result<Option<([u8; 12], bson::Uuid, bool)>> {
        let Some(meta) = self.lookup_collection(db, coll)? else {
            return Ok(None);
        };
        if !meta.capped() {
            return Ok(None);
        }
        let empty = self.capped_usage(&meta.id)?.count == 0;
        Ok(Some((meta.id, meta.uuid, empty)))
    }

    pub(crate) fn has_capped_position(&mut self, key: &[u8]) -> Result<bool> {
        // The generation record is bounded even when the BSON body is large.
        Ok(self
            .inner
            .get_read_only(self.table, &record_generation_key(key)?)?
            .is_some())
    }

    pub(super) fn key_for_insert(
        &mut self,
        metadata: &Collection,
        id: &Bson,
    ) -> Result<Option<(Vec<u8>, [u8; 12])>> {
        if metadata.capped() {
            if self.capped_key(metadata, id)?.is_some() {
                return Ok(None);
            }
            let generation = self.allocate_record_id()?;
            return Ok(Some((
                self.capped_address(&metadata.id, generation)?,
                generation,
            )));
        }
        let (key, existing) = self.locate(&metadata.id, &encode_id(id)?)?;
        if existing.is_some() {
            return Ok(None);
        }
        Ok(Some((key, self.allocate_record_id()?)))
    }

    pub(super) fn lookup_record(
        &mut self,
        metadata: &Collection,
        id: &Bson,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        if metadata.capped() {
            let Some(key) = self.capped_key(metadata, id)? else {
                return Ok(None);
            };
            let bytes = if self.inner.has_read_snapshot() {
                self.inner.get_read_only(self.table, &key)?
            } else {
                self.inner.get(self.table, &key)?
            }
            .ok_or_else(invalid)?;
            return Ok(Some((key, bytes)));
        }
        let (key, value) = self.locate(&metadata.id, &encode_id(id)?)?;
        Ok(value.map(|bytes| (key, bytes)))
    }

    pub(super) fn key_for_record(&mut self, metadata: &Collection, id: &Bson) -> Result<Vec<u8>> {
        if metadata.capped() {
            self.capped_key(metadata, id)?.ok_or_else(invalid)
        } else {
            Ok(self.locate(&metadata.id, &encode_id(id)?)?.0)
        }
    }

    pub(super) fn remove_capped(
        &mut self,
        metadata: &Collection,
        document: &Document,
    ) -> Result<()> {
        let mut usage = self.capped_usage(&metadata.id)?;
        usage.remove(crate::codec::encode(document)?.len() as u64)?;
        usage.save(self, &metadata.id)
    }

    pub(super) fn write_capped(
        &mut self,
        metadata: &Collection,
        document: &Document,
        previous: Option<&Document>,
    ) -> Result<Option<[u8; 12]>> {
        let mut evicted = None;
        let mut usage = self.capped_usage(&metadata.id)?;
        if let Some(old) = previous {
            usage.remove(crate::codec::encode(old)?.len() as u64)?;
        }
        usage.count = usage.count.checked_add(1).ok_or_else(invalid)?;
        usage.bytes = usage
            .bytes
            .checked_add(crate::codec::encode(document)?.len() as u64)
            .ok_or_else(invalid)?;
        if previous.is_none() {
            self.capped_changes.insert(metadata.id);
            // A larger update or a lower collMod limit takes effect on the
            // next insert. Always retain the newest row, even if oversized.
            let maximum =
                crate::key::numeric_i64(metadata.options.get("size").ok_or_else(invalid)?)?
                    .ok_or_else(invalid)? as u64;
            let count = metadata
                .options
                .get_i32("max")
                .map(|n| n as u64)
                .unwrap_or(u64::MAX);
            let (mut start, end) = scan_range(&metadata.id, None)?;
            while usage.count > 1 && (usage.bytes > maximum || usage.count > count) {
                crate::session_cache::check_interrupt()?;
                let (key, value) = self
                    .inner
                    .scan(self.table, &start, Some(&end), 1)?
                    .pop()
                    .ok_or_else(invalid)?;
                usage.remove(value.len() as u64)?;
                evicted = Some(key[13..].try_into().map_err(|_| invalid())?);
                if document.contains_key("_id") {
                    self.erase_record_data(metadata, &decode_document(value)?, &key)?;
                } else {
                    // Only the profiler appends unindexed, id-less rows.
                    self.erase_record_body(metadata, &key)?;
                }
                start = exclusive_after(&key);
            }
        }
        usage.save(self, &metadata.id)?;
        Ok(evicted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Context, Engine};

    fn ids(tx: &mut DocumentTransaction<'_>) -> Result<Vec<i32>> {
        Ok(tx
            .scan("db", "events", None, 8)?
            .into_iter()
            .map(|(_, row)| row.get_i32("_id").unwrap())
            .collect())
    }

    fn seed(store: Arc<Store>) {
        let mut cx = Context::new(Engine::new(store)).unwrap();
        for request in [
            doc! {"create":"events","capped":true,"size":256,"max":2,"$db":"db"},
            doc! {"createIndexes":"events","indexes":[{"key":{"n":1},"name":"n_1","unique":true}],"$db":"db"},
            doc! {"insert":"events","documents":[{"_id":9,"n":1},{"_id":3,"n":2}],"$db":"db"},
        ] {
            let reply = cx.execute(&request, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            assert!(!reply.contains_key("writeErrors"), "{reply:?}");
        }
    }

    fn rollback(store: Arc<Store>) {
        seed(store.clone());
        let mut worker = store.attach_worker().unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.insert("db", "events", &doc! {"_id":5,"n":3})?;
            assert_eq!(ids(tx)?, vec![3, 5]);
            tx.insert("db", "events", &doc! {"_id":8,"n":2})?;
            Ok(())
        });
        assert_eq!(aborted.unwrap_err().code, 11000);
        store
            .transaction(&mut worker, |tx| {
                let meta = tx.metadata("db", "events", false)?.unwrap();
                assert_eq!(ids(tx)?, vec![9, 3]);
                assert_eq!(
                    tx.capped_usage(&meta.id)?,
                    Usage {
                        count: 2,
                        bytes: 42
                    }
                );
                assert!(tx.get("db", "events", &9.into())?.is_some());
                assert!(tx.get("db", "events", &5.into())?.is_none());
                tx.insert("db", "events", &doc! {"_id":11,"n":3})?;
                assert_eq!(ids(tx)?, vec![3, 11]);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn tailable_waiters_observe_commits_between_scan_and_wait() {
        use std::time::{Duration, Instant};
        let store = Store::in_memory().unwrap();
        seed(store.clone());
        let mut worker = store.attach_worker().unwrap();
        let id = store
            .read_transaction(&mut worker, |tx| {
                Ok(tx.tail_info("db", "events")?.unwrap().0)
            })
            .unwrap();
        let mut first = store.subscribe_capped(id);
        let mut second = store.subscribe_capped(id);
        // This abort first evicts a record and later fails a unique index.
        let result = store.transaction(&mut worker, |tx| {
            tx.insert("db", "events", &doc! {"_id":11,"n":3})?;
            tx.insert("db", "events", &doc! {"_id":12,"n":2})
        });
        assert_eq!(result.unwrap_err().code, 11000);
        let short = || Instant::now() + Duration::from_millis(10);
        assert!(!first.wait(short()).unwrap());
        let mut other = store.subscribe_capped([0; 12]);
        store
            .transaction(&mut worker, |tx| {
                tx.insert("db", "events", &doc! {"_id":11,"n":3})
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(first.wait(deadline).unwrap());
        assert!(second.wait(deadline).unwrap());
        assert!(!other.wait(short()).unwrap());
        assert!(!second.wait(short()).unwrap());
    }

    #[test]
    fn tailable_positions_survive_rollback_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        rollback(Store::open(dir.path()).unwrap());
        let store = Store::open(dir.path()).unwrap();
        let mut ctx = Context::new(Engine::new(store)).unwrap();
        let request = doc! {"find":"events","tailable":true,"showRecordId":true,"$db":"db"};
        let opened = ctx.execute(&request, 1);
        let cursor = opened.get_document("cursor").unwrap();
        let positions = |rows: &[Bson]| {
            rows.iter()
                .map(|r| r.as_document().unwrap().get_i64("$recordId").unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(positions(cursor.get_array("firstBatch").unwrap()), [2, 3]);
        // Unrelated inserts advance the global locator but not the capped cursor.
        for collection in ["other", "events"] {
            let insert = doc! {"insert":collection,"documents":[{"_id":42,"n":4}],"$db":"db"};
            assert_eq!(ctx.execute(&insert, 1).get_i32("n"), Ok(1));
        }
        let more = ctx.execute(
            &doc! {"getMore":cursor.get_i64("id").unwrap(),"collection":"events","$db":"db"},
            1,
        );
        let batch = more
            .get_document("cursor")
            .unwrap()
            .get_array("nextBatch")
            .unwrap();
        assert_eq!(positions(batch), [4]);
    }

    #[test]
    fn rollback_restores_evicted_rows_and_secondary_indexes() {
        rollback(Store::in_memory().unwrap());
    }

    #[test]
    fn reopen_and_cleanup_keep_caps_isolated_by_collection() {
        let dir = tempfile::tempdir().unwrap();
        rollback(Store::open(dir.path()).unwrap());
        let store = Store::open(dir.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let retired = store
            .transaction(&mut worker, |tx| {
                let meta = tx.metadata("db", "events", false)?.unwrap();
                assert_eq!(ids(tx)?, vec![3, 11]);
                assert_eq!(
                    tx.capped_usage(&meta.id)?,
                    Usage {
                        count: 2,
                        bytes: 42
                    }
                );
                tx.insert("db", "events", &doc! {"_id":-7,"n":1})?;
                assert_eq!(ids(tx)?, vec![11, -7]);
                assert!(tx.drop_collection("db", "events")?);
                Ok(meta.id)
            })
            .unwrap();
        drop(worker);
        seed(store.clone());
        let mut worker = store.attach_worker().unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        store
            .transaction(&mut worker, |tx| {
                let prefix = identifier_index::prefix(CAPPED_USAGE_KIND, &retired);
                assert_eq!(tx.inner.get(tx.table, &prefix)?, None);
                assert_eq!(ids(tx)?, vec![9, 3]);
                let meta = tx.metadata("db", "events", false)?.unwrap();
                assert_eq!(
                    tx.capped_usage(&meta.id)?,
                    Usage {
                        count: 2,
                        bytes: 42
                    }
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn reject_capped_limits_on_views_without_mutating_the_definition() {
        let mut cx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut run = |command: Document| cx.execute(&command, 1);
        assert_eq!(
            run(doc! {"create":"v","viewOn":"events","$db":"db"}).get_f64("ok"),
            Ok(1.0)
        );
        for option in ["cappedSize", "cappedMax"] {
            assert_eq!(
                run(doc! {"collMod":"v",option:120,"$db":"db"}).get_i32("code"),
                Ok(72)
            );
        }
        assert_eq!(run(doc! {"find":"v","$db":"db"}).get_f64("ok"), Ok(1.0));
    }
}
