//! Per-server index access statistics. Only committed DDL publishes or
//! retires counters. Reads count selected user plans, independently of the
//! number of keys, document fetches or getMore requests they require.
use super::*;
use std::collections::HashMap;

type Id = [u8; 12];

#[derive(Clone, Copy)]
struct Counter {
    since: bson::DateTime,
    ops: i64,
    scans: i64,
    non_tailable: i64,
}

impl Counter {
    fn new() -> Self {
        Self {
            since: bson::DateTime::now(),
            ops: 0,
            scans: 0,
            non_tailable: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct Registry {
    databases: Mutex<HashMap<String, HashMap<Id, Counter>>>,
}

pub(super) enum Change {
    Register(String, Id),
    Remove(String, Id),
    DropDatabase(String),
}

impl Registry {
    // The identifier entry follows the collection's lifetime, including
    // clustered collections with no separate primary index.
    pub(super) fn scans(&self, db: &str, id: Id) -> Document {
        let databases = self.databases.lock().unwrap_or_else(|e| e.into_inner());
        let (total, ordinary) = databases
            .get(db)
            .and_then(|m| m.get(&id))
            .map_or((0, 0), |c| (c.scans, c.non_tailable));
        doc! {"collectionScans":{"total":total,"nonTailable":ordinary}}
    }

    pub(super) fn publish(&self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        let mut databases = self.databases.lock().unwrap_or_else(|e| e.into_inner());
        for change in changes {
            match change {
                Change::Register(database, id) => {
                    databases
                        .entry(database)
                        .or_default()
                        .insert(id, Counter::new());
                }
                Change::Remove(database, id) => {
                    if let Some(indexes) = databases.get_mut(&database) {
                        indexes.remove(&id);
                        if indexes.is_empty() {
                            databases.remove(&database);
                        }
                    }
                }
                Change::DropDatabase(database) => {
                    databases.remove(&database);
                }
            }
        }
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn index_stats_source(
        &mut self,
        db: &str,
        name: &str,
    ) -> Result<(String, Vec<Bson>)> {
        if self.logical_bucket(db, name)?.is_some() {
            return Ok((name.to_owned(), Vec::new()));
        }
        self.resolve_view(db, name)
    }

    pub(super) fn register_indexes(&mut self, database: &str, metadata: &Collection) {
        self.index_changes
            .push(Change::Register(database.into(), metadata.identifier));
        for index in metadata
            .indexes
            .iter()
            .filter(|index| index.build.is_none())
        {
            self.index_changes
                .push(Change::Register(database.into(), index.id));
        }
    }

    pub(super) fn forget_indexes(&mut self, database: &str, metadata: &Collection) {
        self.index_changes
            .push(Change::Remove(database.into(), metadata.identifier));
        for index in &metadata.indexes {
            self.index_changes
                .push(Change::Remove(database.into(), index.id));
        }
    }

    pub(crate) fn index_access(&self, database: &str, id: Id) {
        // A concurrent drop may retire a snapshot's index. Never reintroduce
        // an old counter or attribute its activity to a replacement by name.
        let mut databases = self
            .index_usage
            .databases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(index) = databases.get_mut(database).and_then(|db| db.get_mut(&id)) {
            index.ops = index.ops.saturating_add(1);
        }
    }

    pub(crate) fn identifier_access(&mut self, database: &str, collection: &str) -> Result<()> {
        if let Some((_, id)) = self.collection_scan_identity(database, collection)? {
            self.index_access(database, id);
        }
        Ok(())
    }

    pub(crate) fn scanned_collection(&self, db: &str, id: Id, tailable: bool) {
        let mut databases = self
            .index_usage
            .databases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(counter) = databases
            .get_mut(db)
            .and_then(|entries| entries.get_mut(&id))
        {
            counter.scans = counter.scans.saturating_add(1);
            if !tailable {
                counter.non_tailable = counter.non_tailable.saturating_add(1);
            }
        }
    }

    pub(crate) fn natural_access(&mut self, db: &str, collection: &str) -> Result<()> {
        if let Some((_, id)) = self.collection_scan_identity(db, collection)? {
            self.scanned_collection(db, id, false);
        }
        Ok(())
    }

    pub(crate) fn index_stats(&mut self, database: &str, collection: &str) -> Result<Snapshot> {
        let mut writer = SnapshotWriter::new()?;
        let (metadata, series) = if let Some(bucket) = self.logical_bucket(database, collection)? {
            (bucket.metadata, Some(bucket.series))
        } else {
            let Some(metadata) = self.lookup_collection(database, collection)? else {
                return writer.finish();
            };
            (metadata, None)
        };
        let operation = crate::operation::registry()?;
        let host = operation.host();
        // Copy counters in one critical section. File and BSON operations
        // must not block concurrent readers of any database.
        let values = {
            let databases = self
                .index_usage
                .databases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let indexes = databases.get(database);
            std::iter::once(metadata.identifier)
                .chain(metadata.indexes.iter().map(|index| index.id))
                .map(|id| {
                    indexes
                        .and_then(|db| db.get(&id))
                        .copied()
                        .unwrap_or_else(Counter::new)
                })
                .collect::<Vec<_>>()
        };
        let mut push = |spec: Document, counter: Counter, building: bool| -> Result<()> {
            crate::session_cache::check_interrupt()?;
            let spec = if let Some(series) = &series {
                let Some(logical) = series.logical_index(spec) else {
                    return Ok(());
                };
                logical
            } else {
                spec
            };
            let mut item = doc! {
                "name":spec.get_str("name").expect("normalized name"),
                "key":spec.get_document("key").expect("normalized pattern"),
                "host":host,
                "accesses":{"ops":counter.ops,"since":counter.since},
                "spec":spec,
            };
            if crate::router::active() {
                item.insert("shard", "config");
            }
            if series.is_some() {
                let key = item.get("key").expect("normalized pattern").clone();
                item.remove("key");
                item.insert("key", key);
            }
            if building {
                item.insert("building", true);
            }
            writer.push(&item)
        };
        if !metadata.idless(collection) && !metadata.clustered() {
            push(metadata.identifier_spec(), values[0], false)?;
        }
        for (index, counter) in metadata.indexes.iter().zip(values.into_iter().skip(1)) {
            push(index.information(), counter, index.build.is_some())?;
        }
        writer.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(store: &Store, worker: &mut Worker) -> [Id; 2] {
        let index = crate::index_spec::normalize(&doc! {"key":{"x":1},"name":"x"}).unwrap();
        store
            .create_indexes(worker, "usage", "c", &[index])
            .unwrap();
        store
            .read_transaction(worker, |tx| {
                let metadata = tx.lookup_collection("usage", "c")?.unwrap();
                let ids = [metadata.identifier, metadata.indexes[0].id];
                for id in ids {
                    tx.index_access("usage", id);
                }
                Ok(ids)
            })
            .unwrap()
    }

    fn counters(store: &Store, database: &str) -> HashMap<Id, i64> {
        let map = store.index_usage.databases.lock().unwrap();
        map.get(database)
            .map(|entries| entries.iter().map(|(id, value)| (*id, value.ops)).collect())
            .unwrap_or_default()
    }

    #[test]
    fn rolled_back_ddl_never_publishes_or_discards_counters() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        let ids = setup(&store, &mut worker);
        let before = counters(&store, "usage");
        assert_eq!(before, HashMap::from([(ids[0], 1), (ids[1], 1)]));
        let failed: Result<()> = store.transaction(&mut worker, |tx| {
            tx.drop_collection("usage", "c")?;
            tx.create_collection("usage", "new")?;
            tx.drop_database("usage")?;
            Err(Error::bad_value("roll back test"))
        });
        assert_eq!(failed.unwrap_err().code, 2);
        assert_eq!(counters(&store, "usage"), before);
        store
            .transaction(&mut worker, |tx| tx.drop_database("usage"))
            .unwrap();
        assert!(counters(&store, "usage").is_empty());
    }

    #[test]
    fn old_snapshot_cannot_charge_a_recreated_index() {
        let directory = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(directory.path()).unwrap(),
        ] {
            replace_during_read(&store);
        }
    }

    fn replace_during_read(store: &Store) {
        let mut reader = store.attach_worker().unwrap();
        let ids = setup(store, &mut reader);
        store
            .read_transaction(&mut reader, |tx| {
                let replacement = std::thread::scope(|scope| {
                    scope
                        .spawn(|| -> Result<_> {
                            let mut writer = store.attach_worker()?;
                            store.transaction(&mut writer, |write| {
                                write.drop_collection("usage", "c")?;
                                Ok(())
                            })?;
                            Ok(setup(store, &mut writer))
                        })
                        .join()
                        .unwrap()
                })?;
                assert_ne!(ids, replacement);
                tx.identifier_access("usage", "c")?;
                let old = tx.lookup_collection("usage", "c")?.unwrap();
                assert_eq!(old.indexes[0].id, ids[1]);
                tx.index_access("usage", old.indexes[0].id);
                tx.scanned_collection("usage", old.identifier, true);
                tx.natural_access("usage", "c")?;
                assert_eq!(
                    store.index_usage.scans("usage", replacement[0]),
                    doc! {"collectionScans":{"total":0_i64,"nonTailable":0_i64}}
                );
                assert_eq!(
                    counters(store, "usage"),
                    HashMap::from([(replacement[0], 1), (replacement[1], 1)])
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn snapshot_keeps_old_indexes_through_rebuild_and_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(directory.path()).unwrap(),
        ] {
            let mut reader = store.attach_worker().unwrap();
            let old = setup(&store, &mut reader);
            store
                .transaction(&mut reader, |tx| {
                    tx.insert("usage", "c", &doc! {"_id":1, "x":2})
                })
                .unwrap();
            store
                .read_transaction(&mut reader, |tx| {
                    let next = std::thread::scope(|scope| {
                        scope
                            .spawn(|| -> Result<_> {
                                let mut writer = store.attach_worker()?;
                                store.rebuild_indexes(&mut writer, "usage", "c")?;
                                while store.reclaim_batch(&mut writer)? {}
                                store.read_transaction(&mut writer, |tx| {
                                    let data = tx.lookup_collection("usage", "c")?.unwrap();
                                    Ok([data.identifier, data.indexes[0].id])
                                })
                            })
                            .join()
                            .unwrap()
                    })?;
                    assert_ne!(old[0], next[0]);
                    assert_ne!(old[1], next[1]);
                    assert_eq!(tx.identifier_record_count("usage", "c")?, 1);
                    tx.validate_secondary_cursor("usage", "c", &old[1])?;
                    tx.identifier_access("usage", "c")?;
                    tx.index_access("usage", old[1]);
                    assert_eq!(
                        counters(&store, "usage"),
                        HashMap::from([(next[0], 0), (next[1], 0)])
                    );
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn restarting_reopens_ready_indexes_with_fresh_counters() {
        let directory = tempfile::tempdir().unwrap();
        let ids = {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            setup(&store, &mut worker)
        };
        let store = Store::open(directory.path()).unwrap();
        assert_eq!(
            counters(&store, "usage"),
            HashMap::from([(ids[0], 0), (ids[1], 0)])
        );
    }
}
