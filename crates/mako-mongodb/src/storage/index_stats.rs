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
}

impl Counter {
    fn new() -> Self {
        Self {
            since: bson::DateTime::now(),
            ops: 0,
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
    pub(super) fn register_indexes(&mut self, database: &str, metadata: &Collection) {
        self.index_changes
            .push(Change::Register(database.into(), metadata.generation));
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
            .push(Change::Remove(database.into(), metadata.generation));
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
        if let Some(id) = self.collection_generation(database, collection)? {
            self.index_access(database, id);
        }
        Ok(())
    }

    pub(crate) fn index_stats(&mut self, database: &str, collection: &str) -> Result<Snapshot> {
        let mut writer = SnapshotWriter::new()?;
        let Some(metadata) = self.lookup_collection(database, collection)? else {
            return writer.finish();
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
            std::iter::once(metadata.generation)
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
            let mut item = doc! {
                "name":spec.get_str("name").expect("normalized name"),
                "key":spec.get_document("key").expect("normalized pattern"),
                "host":host,
                "accesses":{"ops":counter.ops,"since":counter.since},
                "spec":spec,
            };
            if building {
                item.insert("building", true);
            }
            writer.push(&item)
        };
        push(Collection::identifier_index_spec(), values[0], false)?;
        for (index, counter) in metadata.indexes.iter().zip(values.into_iter().skip(1)) {
            push(index.information(), counter, index.build.is_some())?;
        }
        writer.finish()
    }
}

pub(crate) const NAME: &str = "$indexStats";

pub(crate) fn validate(value: &Bson, strict: bool) -> Result<()> {
    if strict {
        return Err(Error::new(
            323,
            "APIStrictError",
            "$indexStats is not allowed with 'apiStrict: true' in API Version 1",
        ));
    }
    if !value.as_document().is_some_and(Document::is_empty) {
        return Err(Error::new(
            28803,
            "Location28803",
            "The $indexStats stage specification must be an empty object",
        ));
    }
    Ok(())
}

pub(crate) fn placement() -> Error {
    Error::new(
        40602,
        "Location40602",
        "$indexStats is only valid as the first stage in a pipeline",
    )
}

pub(crate) fn source<'a>(
    stages: &[Bson],
    collection: Option<&'a str>,
    context: &crate::expression::Context,
    allow_disk: bool,
) -> Result<Option<(&'a str, crate::aggregate::Pipeline)>> {
    let mut found = false;
    let mut misplaced = false;
    for (index, stage) in stages.iter().enumerate() {
        if let Some(value) = stage.as_document().unwrap().get(NAME) {
            validate(value, context.api_strict())?;
            found = true;
            misplaced |= index != 0;
        }
    }
    if !found {
        return Ok(None);
    }
    let first = stages[0].as_document().unwrap().keys().next().unwrap();
    // A nested stage error during parsing precedes namespace validation.
    // Position checks on subsequent source stages happen after it.
    let tail = if first == NAME && !misplaced {
        match crate::aggregate::Pipeline::parse_external(&stages[1..], context, allow_disk) {
            Ok(pipeline) => Some(pipeline),
            Err(error) if collection.is_none() && error.code == 40602 => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let Some(collection) = collection else {
        if first == "$documents" || first == crate::storage::catalog_stage::NAME {
            return Err(placement());
        }
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("{{aggregate: 1}} is not valid for '{first}'; a collection is required."),
        ));
    };
    if first == "$documents" {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "'$documents' can only be run with {aggregate: 1}",
        ));
    }
    Ok(Some((collection, tail.ok_or_else(placement)?)))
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
                let ids = [metadata.generation, metadata.indexes[0].id];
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
                assert_eq!(
                    counters(store, "usage"),
                    HashMap::from([(replacement[0], 1), (replacement[1], 1)])
                );
                Ok(())
            })
            .unwrap();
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
