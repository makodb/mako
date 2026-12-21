//! Index filters share the lifetime of a collection and its local planner.
//! Each read keeps the filter snapshot from the same catalog epoch as its data.
use super::{Cache, Key, Namespace};
use crate::{
    error::{Error, Result},
    expression::Context,
    hint::Hint,
    plan_cache_clear::{object, Selection},
    query::Query,
    sort::Sort,
    storage::DocumentTransaction,
};
use bson::{doc, Bson, Document};
use std::{cmp::Ordering, collections::HashMap, sync::Arc};

pub(crate) fn help(name: &str) -> &'static str {
    match name {
        "planCacheSetFilter" => "Sets index filter for a query shape. Overrides existing filter.",
        "planCacheListFilters" => "Displays index filters for all query shapes in a collection.",
        "planCacheClearFilters" => "Clears index filter for a single query shape or, if the query shape is omitted, all filters for the collection.",
        _ => unreachable!(),
    }
}

pub(crate) type Snapshot = HashMap<Namespace, Arc<Collection>>;

#[derive(Default, Clone)]
pub(crate) struct Collection {
    entries: HashMap<Key, Arc<Filter>>,
    bytes: usize,
}

impl Collection {
    pub(super) fn contains(&self, key: &Key) -> bool {
        let mut shape = key.clone().for_filter();
        shape.api_strict = false;
        shape.secondary.clear();
        self.entries.contains_key(&shape)
    }

    fn update(&mut self, key: Key, filter: Option<Filter>) -> Result<()> {
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.bytes;
        }
        if let Some(filter) = filter {
            // listFilters has no cursor. Reserve room for the reply envelope
            // and array offsets so every stored set can be listed and cleared.
            self.bytes += filter.bytes;
            if self.bytes > crate::MAX_BSON_BYTES - 256 {
                return Err(Error::new(
                    146,
                    "ExceededMemoryLimit",
                    "index filters exceed the maximum BSON response size",
                ));
            }
            self.entries.insert(key, Arc::new(filter));
        }
        Ok(())
    }
}

pub(crate) struct Filter {
    row: Document,
    bytes: usize,
    patterns: usize,
}

impl Filter {
    fn parse(command: &Document, context: &Context) -> Result<(Key, Self)> {
        let indexes = command
            .get("indexes")
            .ok_or_else(|| Error::bad_value("required field indexes missing"))?;
        let indexes = indexes
            .as_array()
            .ok_or_else(|| Error::bad_value("required field indexes must be an array"))?;
        let (patterns, count) = Self::normalize(indexes)?;
        if !command.contains_key("query") {
            return Err(Error::bad_value("required field query missing"));
        }
        let Selection::Shape(key) = Selection::parse(command, context)? else {
            unreachable!()
        };
        let mut sort = object(command, "sort")?;
        if sort.contains_key("$natural") {
            sort.clear();
        }
        let mut row = doc! {
            "query":object(command,"query")?,
            "sort":sort,
            "projection":object(command,"projection")?,
        };
        if let Some(value) = &key.collation {
            row.insert("collation", crate::codec::decode(value)?);
        }
        row.insert("indexes", patterns);
        let bytes = crate::codec::encode(&row)?.len() + 12;
        Ok((
            key,
            Self {
                row,
                bytes,
                patterns: count,
            },
        ))
    }

    pub(crate) fn from_settings(indexes: &[Bson]) -> Result<Self> {
        let (values, patterns) = Self::normalize(indexes)?;
        let row = doc! {"indexes":values};
        let bytes = crate::codec::encode(&row)?.len();
        Ok(Self {
            row,
            patterns,
            bytes,
        })
    }

    fn normalize(indexes: &[Bson]) -> Result<(Vec<Bson>, usize)> {
        if indexes.is_empty() {
            return Err(Error::bad_value(
                "required field indexes must contain at least one index",
            ));
        }
        let mut patterns = Vec::new();
        let mut names = Vec::new();
        for value in indexes {
            match value {
                Bson::String(_) | Bson::RawString(_) => names.push(value.clone()),
                Bson::Document(spec) if spec.is_empty() => {
                    return Err(Error::bad_value("index specification cannot be empty"))
                }
                Bson::Document(_) => patterns.push(value.clone()),
                _ => {
                    return Err(Error::bad_value(
                        "each item in indexes must be an object or string",
                    ))
                }
            }
        }
        // Patterns use BSON comparison, including numeric equivalence, and
        // precede the unordered set of index names in listFilters.
        let mut comparison = Ok(());
        patterns.sort_by(|a, b| {
            crate::compare::compare(a, b).unwrap_or_else(|error| {
                comparison = Err(error);
                Ordering::Equal
            })
        });
        comparison?;
        patterns.dedup_by(|a, b| matches!(crate::compare::compare(a, b), Ok(Ordering::Equal)));
        names.sort_by(|a, b| a.as_string_bytes().cmp(&b.as_string_bytes()));
        names.dedup();
        let count = patterns.len();
        patterns.extend(names);
        Ok((patterns, count))
    }

    fn allows(&self, name: &[u8], key: &Bson) -> Result<bool> {
        let (patterns, names) = self
            .row
            .get_array("indexes")
            .unwrap()
            .split_at(self.patterns);
        if names
            .binary_search_by(|v| v.as_string_bytes().unwrap().cmp(name))
            .is_ok()
        {
            return Ok(true);
        }
        let mut error = None;
        let _binary = crate::collation::Collation::default().enter();
        let found = patterns.binary_search_by(|value| {
            crate::compare::compare(value, key).unwrap_or_else(|e| {
                error = Some(e);
                Ordering::Equal
            })
        });
        if let Some(e) = error {
            return Err(e);
        }
        Ok(found.is_ok())
    }

    pub(crate) fn secondary(&self, spec: &Document) -> Result<bool> {
        self.allows(
            spec.get("name").unwrap().as_string_bytes().unwrap(),
            spec.get("key").unwrap(),
        )
    }

    pub(crate) fn identifier(&self) -> Result<bool> {
        self.allows(b"_id_", &Bson::Document(doc! {"_id":1}))
    }
}

#[derive(Default)]
pub(crate) struct Policy {
    filter: Option<Arc<Filter>>,
    exclude_id: bool,
    clustered_hint: Option<Box<Hint>>,
    pub(crate) forward_clustered_sort: bool,
}

impl Policy {
    pub(crate) fn from_settings(filter: Arc<Filter>) -> Result<Self> {
        Ok(Self {
            exclude_id: !filter.identifier()?,
            filter: Some(filter),
            ..Self::default()
        })
    }

    pub(crate) fn active(&self) -> bool {
        self.filter.is_some()
    }

    pub(crate) fn hint<'a>(&'a self, supplied: &'a Hint) -> &'a Hint {
        if self.active() {
            &Hint::None
        } else {
            self.clustered_hint.as_deref().unwrap_or(supplied)
        }
    }

    pub(crate) fn identifier(&self) -> bool {
        !self.exclude_id
    }

    pub(crate) fn secondary(&self, spec: &Document) -> Result<bool> {
        self.filter.as_ref().map_or(Ok(true), |f| f.secondary(spec))
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn index_filter(
        &mut self,
        database: &str,
        collection: &str,
        query: &Query,
        sort: Option<&Sort>,
        fields: impl FnOnce() -> Vec<bson::FieldName>,
        hint: &Hint,
    ) -> Result<Policy> {
        let unfiltered = Policy {
            clustered_hint: self.clustered_hint(database, collection, hint)?,
            forward_clustered_sort: sort.is_some_and(Sort::sorts_identifier)
                && !crate::collation::matches_identifier()
                && query.has_clustered_range()
                && self.record_layout(database, collection)?.1,
            ..Policy::default()
        };
        // The common case skips both the catalog lookup and shape serialization.
        if self.index_filters().is_empty() {
            return Ok(unfiltered);
        }
        let Some(namespace) = self.plan_cache_namespace(database, collection)? else {
            return Ok(unfiltered);
        };
        let Some(filters) = self.index_filters().get(&namespace) else {
            return Ok(unfiltered);
        };
        let key = match sort.filter(|s| s.natural_reverse.is_none()) {
            Some(sort) => Key::sorted(query, fields(), sort, false)?,
            None => Key::new(query, fields(), None, false)?,
        };
        let Some(filter) = filters.entries.get(&key.for_filter()) else {
            return Ok(unfiltered);
        };
        // An unhinted point lookup can bypass the multi-plan optimizer.
        let fast = !hint.explicit() && query.fast_point_id().is_some();
        Ok(Policy {
            clustered_hint: None,
            forward_clustered_sort: unfiltered.forward_clustered_sort,
            filter: Some(Arc::clone(filter)),
            exclude_id: !fast && !filter.identifier()?,
        })
    }
}

// The storage gate serializes filter commands with DDL. Publish changes only
// after commit, invalidating plans in both strict and ordinary API modes.
pub(crate) struct Change {
    namespace: Namespace,
    shape: Option<Key>,
    replacement: Option<Arc<Collection>>,
}

impl Change {
    pub(super) fn apply(&self, cache: &mut Cache) {
        if self.shape.is_none() && self.replacement.is_some() {
            // Clearing all filters evicts only plans affected by a filter.
            cache.epoch = Arc::new((*cache.epoch).clone());
            if let Some(entries) = cache.collections.get_mut(&self.namespace) {
                entries.retain(|_, entry| !entry.filtered);
                if entries.is_empty() {
                    cache.collections.remove(&self.namespace);
                }
            }
        } else {
            cache.clear(&self.namespace, self.shape.as_ref());
        }
        if let Some(filters) = &self.replacement {
            let snapshot = Arc::make_mut(&mut cache.epoch);
            if filters.entries.is_empty() {
                snapshot.remove(&self.namespace);
            } else {
                snapshot.insert(self.namespace.clone(), Arc::clone(filters));
            }
        }
    }
}

pub(crate) fn execute(
    tx: &mut DocumentTransaction<'_>,
    name: &str,
    command: &Document,
    namespace: Option<Namespace>,
    context: &Context,
) -> Result<Document> {
    let current = namespace.as_ref().and_then(|ns| tx.index_filters().get(ns));
    if name == "planCacheListFilters" {
        let rows: Vec<_> = current
            .into_iter()
            .flat_map(|c| c.entries.values())
            .map(|f| f.row.clone())
            .collect();
        return Ok(doc! {"filters":rows,"ok":1.0});
    }
    let Some(namespace) = namespace else {
        if name == "planCacheSetFilter" {
            return Err(Error::bad_value("no such collection"));
        }
        return Ok(doc! {"ok":1.0});
    };
    let (shape, filter) = if name == "planCacheSetFilter" {
        let (key, filter) = Filter::parse(command, context)?;
        (Some(key), Some(filter))
    } else {
        match Selection::parse(command, context)? {
            Selection::All => (None, None),
            Selection::Shape(key) => (Some(key), None),
        }
    };
    let replacement = if name == "planCacheClear" {
        None
    } else if let Some(key) = &shape {
        let mut next = current.cloned().unwrap_or_default();
        Arc::make_mut(&mut next).update(key.clone(), filter)?;
        Some(next)
    } else {
        Some(Arc::default())
    };
    tx.queue_cache_change(Change {
        namespace,
        shape,
        replacement,
    });
    Ok(doc! {"ok":1.0})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Store, Worker};

    fn change(store: &Store, worker: &mut Worker, index: &str, abort: bool) -> Result<()> {
        store.transaction(worker, |tx| {
            let ns = tx.plan_cache_namespace("idx", "c")?;
            execute(
                tx,
                "planCacheSetFilter",
                &doc! {"query":{"k":1},"indexes":[index]},
                ns,
                &store.expression_context().for_query(),
            )?;
            if abort {
                return Err(Error::bad_value("abort change"));
            }
            Ok(())
        })
    }

    fn check(tx: &mut DocumentTransaction<'_>, name: &str) -> Result<()> {
        let query = Query::parse(&doc! {"k":2})?;
        let policy = tx.index_filter("idx", "c", &query, None, Vec::new, &Hint::None)?;
        assert!(policy.active());
        assert!(policy.secondary(&doc! {"key":{"k":1},"name":name})?);
        assert!(!policy.secondary(&doc! {"key":{"k":1},"name":"unrelated"})?);
        Ok(())
    }

    #[test]
    fn filter_snapshots_survive_rollback_and_concurrent_replacement() {
        let directory = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(directory.path()).unwrap(),
        ] {
            let mut reader = store.attach_worker().unwrap();
            store
                .transaction(&mut reader, |tx| tx.create_collection("idx", "c"))
                .unwrap();
            change(&store, &mut reader, "initial", false).unwrap();
            assert!(change(&store, &mut reader, "aborted", true).is_err());
            let aborted: Result<()> = store.transaction(&mut reader, |tx| {
                tx.drop_collection("idx", "c")?;
                Err(Error::bad_value("abort drop"))
            });
            assert!(aborted.is_err());
            store
                .read_transaction(&mut reader, |tx| {
                    check(tx, "initial")?;
                    std::thread::scope(|scope| {
                        scope
                            .spawn(|| {
                                let mut writer = store.attach_worker().unwrap();
                                change(&store, &mut writer, "new", false).unwrap()
                            })
                            .join()
                            .unwrap();
                    });
                    check(tx, "initial")?;
                    let ns = tx.plan_cache_namespace("idx", "c")?.unwrap();
                    let key = Key::new(&Query::parse(&doc! {"k": 1})?, Vec::new(), None, false)?;
                    for _ in 0..2 {
                        tx.plan_cache()?.record(
                            ns.clone(),
                            key.clone(),
                            super::super::Plan { index: 0, works: 1 },
                        );
                    }
                    Ok(())
                })
                .unwrap();
            store
                .read_transaction(&mut reader, |tx| {
                    check(tx, "new")?;
                    let ns = tx.plan_cache_namespace("idx", "c")?.unwrap();
                    let key = Key::new(&Query::parse(&doc! {"k": 1})?, Vec::new(), None, false)?;
                    assert!(tx.plan_cache()?.get(&ns, &key).is_none());
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn filters_are_local_to_the_running_store() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.create_collection("idx", "c"))
                .unwrap();
            change(&store, &mut worker, "candidate", false).unwrap();
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                assert!(tx.plan_cache_namespace("idx", "c")?.is_some());
                assert!(tx.index_filters().is_empty());
                Ok(())
            })
            .unwrap();
    }
}
