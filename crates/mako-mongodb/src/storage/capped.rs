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

pub(crate) struct TailInfo {
    pub id: [u8; 12],
    pub uuid: bson::Uuid,
    pub empty: bool,
    pub clustered: bool,
}

impl DocumentTransaction<'_> {
    pub(super) fn capped_usage(&mut self, id: &[u8; 12]) -> Result<Usage> {
        let key = identifier_index::prefix(CAPPED_USAGE_KIND, id);
        match self.inner.get(self.table, &key)? {
            Some(value) => Usage::decode(&value),
            None => Ok(Usage::default()),
        }
    }

    pub(crate) fn tail_info(&mut self, db: &str, coll: &str) -> Result<Option<TailInfo>> {
        let Some(meta) = self.lookup_collection(db, coll)? else {
            return Ok(None);
        };
        if !meta.capped() {
            return Ok(None);
        }
        let empty = self.capped_usage(&meta.id)?.count == 0;
        Ok(Some(TailInfo {
            id: meta.id,
            uuid: meta.uuid,
            empty,
            clustered: meta.clustered(),
        }))
    }

    pub(crate) fn has_capped_position(&mut self, key: &[u8]) -> Result<bool> {
        // The generation record is bounded even when the BSON body is large.
        Ok(self
            .inner
            .get_read_only(self.table, &record_generation_key(key)?)?
            .is_some())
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
            // Capped conversion preserves a clustered record store. The
            // reference applies its TTL policy, without insertion-order
            // eviction even when cappedSize or cappedMax is present.
            if metadata.clustered() {
                usage.save(self, &metadata.id)?;
                return Ok(None);
            }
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
            // Only oplog rows carry the retention clock. Diagnostic rows
            // with generated IDs can also use a capped store without an index.
            let truncation = (!document.contains_key("_id")
                && metadata.idless(crate::replica::OPLOG)
                && usage.bytes > maximum)
                .then(std::time::Instant::now);
            let cutoff = truncation
                .filter(|_| self.oplog.retain_for_hours > 0.0)
                .map(|_| {
                    bson::DateTime::now()
                        .timestamp_millis()
                        .saturating_sub((self.oplog.retain_for_hours * 3_600_000.0).ceil() as i64)
                });
            while usage.count > 1 && (usage.bytes > maximum || usage.count > count) {
                crate::session_cache::check_interrupt()?;
                let (key, value) = self
                    .inner
                    .scan(self.table, &start, Some(&end), 1)?
                    .pop()
                    .ok_or_else(invalid)?;
                if let Some(cutoff) = cutoff {
                    // The wall clock sets the retention period. Logical timestamps
                    // can move ahead of it when a client advances cluster time.
                    let wall = bson::RawDocument::from_bytes(&value)
                        .map_err(|_| invalid())?
                        .get_datetime("wall")
                        .map_err(|_| invalid())?;
                    if wall.timestamp_millis() >= cutoff {
                        break;
                    }
                }
                usage.remove(value.len() as u64)?;
                evicted = Some(key[13..].try_into().map_err(|_| invalid())?);
                if document.contains_key("_id") {
                    self.erase_record_data(metadata, &decode_document(value)?, &key)?;
                } else {
                    // The profiler and the oplog append unindexed rows.
                    if metadata.idless(crate::replica::OPLOG) {
                        self.forget_images(&value)?;
                    }
                    self.erase_record_body(metadata, &key)?;
                }
                start = exclusive_after(&key);
            }
            if let Some(started) = truncation.filter(|_| evicted.is_some()) {
                self.oplog.truncations += 1;
                self.oplog.micros += started.elapsed().as_micros() as i64;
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
                Ok(tx.tail_info("db", "events")?.unwrap().id)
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
