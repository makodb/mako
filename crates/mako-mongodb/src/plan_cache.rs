//! Collection-local classic plan choices. Bounds and predicates are rebuilt
//! from each request; the cache retains the winning access path and work budget.
use crate::{error::Result, query::Query};
use bson::FieldPath;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, MutexGuard};

pub(crate) mod filters;
pub(crate) mod stats;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Key {
    predicate: Vec<u8>,
    collation: Option<Arc<[u8]>>,
    fields: Vec<bson::FieldName>,
    reverse: Option<bool>,
    pub api_strict: bool,
    sort: Vec<(bson::FieldName, bool)>,
    // Candidate ordinals are meaningful only under the same ordered set
    // of index identities and multikey paths.
    secondary: Vec<SecondaryFamily>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct SecondaryFamily {
    index: [u8; 12],
    paths: Option<Vec<BTreeSet<usize>>>,
}

impl Key {
    pub fn new(
        query: &Query,
        fields: Vec<bson::FieldName>,
        reverse: Option<bool>,
        api_strict: bool,
    ) -> Result<Self> {
        Ok(Self {
            predicate: query.cache_shape()?,
            collation: crate::collation::cache_key(),
            fields,
            reverse,
            api_strict,
            sort: Vec::new(),
            secondary: Vec::new(),
        })
    }
    pub fn sorted(
        query: &Query,
        fields: Vec<bson::FieldName>,
        sort: &crate::sort::Sort,
        api_strict: bool,
    ) -> Result<Self> {
        let mut key = Self::new(query, fields, None, api_strict)?;
        if sort.sorts_identifier() {
            key.reverse = Some(!sort.fields[0].1);
        } else {
            key.sort = sort
                .fields
                .iter()
                .map(|(path, direction)| (path.join_names("."), *direction))
                .collect();
        }
        Ok(key)
    }

    pub fn with_secondary(mut self, index: &crate::secondary_scan::Index) -> Self {
        self.secondary.push(SecondaryFamily {
            index: index.id,
            paths: index.paths.clone(),
        });
        self
    }

    fn for_filter(mut self) -> Self {
        if crate::collation::inherited() {
            self.collation = None;
        }
        self
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Namespace {
    pub database: String,
    pub collection: String,
    pub generation: [u8; 12],
}

pub(crate) enum Invalidation {
    Command(Box<filters::Change>),
    Database(String),
    Drop(String, String),
    Collection(String, String),
    Rename(String, String, String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Plan {
    pub index: usize,
    pub works: usize,
}

#[derive(Clone)]
struct Entry {
    plan: Plan,
    active: bool,
    filtered: bool,
    inherited: bool,
    touched: u64,
    info: Arc<stats::Info>,
}

pub(crate) struct Cache {
    collections: HashMap<Namespace, HashMap<Key, Entry>>,
    sequence: u64,
    capacity: usize,
    epoch: Arc<filters::Snapshot>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            collections: HashMap::new(),
            sequence: 0,
            capacity: 5000,
            epoch: Arc::default(),
        }
    }
}

impl Cache {
    pub fn epoch(&self) -> Arc<filters::Snapshot> {
        Arc::clone(&self.epoch)
    }
    fn tick(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    pub fn get(&mut self, namespace: &Namespace, key: &Key) -> Option<Plan> {
        let touched = self.tick();
        let entry = self.collections.get_mut(namespace)?.get_mut(key)?;
        entry.touched = touched;
        entry.active.then_some(entry.plan)
    }

    pub fn record(&mut self, namespace: Namespace, key: Key, plan: Plan) {
        let info = stats::Info::new(&key, None);
        self.record_with_info(namespace, key, plan, info);
    }

    fn record_with_info(
        &mut self,
        namespace: Namespace,
        key: Key,
        plan: Plan,
        info: Arc<stats::Info>,
    ) {
        let touched = self.tick();
        let filtered = self
            .epoch
            .get(&namespace)
            .is_some_and(|filters| filters.contains(&key));
        let entries = self.collections.entry(namespace).or_default();
        if let Some(entry) = entries.get_mut(&key) {
            entry.touched = touched;
            if plan.works <= entry.plan.works {
                entry.plan = plan;
                entry.active = true;
                entry.filtered = filtered;
                entry.inherited = crate::collation::inherited();
                entry.info = info;
            } else if !entry.active {
                entry.plan = Plan {
                    index: plan.index,
                    works: entry
                        .plan
                        .works
                        .saturating_mul(2)
                        .max(entry.plan.works.saturating_add(1)),
                };
            }
            return;
        }
        if entries.len() >= self.capacity {
            if let Some(key) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(key, _)| key.clone())
            {
                entries.remove(&key);
            }
        }
        entries.insert(
            key,
            Entry {
                plan,
                active: false,
                filtered,
                inherited: crate::collation::inherited(),
                touched,
                info,
            },
        );
    }

    pub fn deactivate(&mut self, namespace: &Namespace, key: &Key) {
        if let Some(entry) = self
            .collections
            .get_mut(namespace)
            .and_then(|entries| entries.get_mut(key))
        {
            entry.active = false;
        }
    }

    pub fn clear(&mut self, namespace: &Namespace, key: Option<&Key>) {
        self.epoch = Arc::new((*self.epoch).clone());
        let Some(key) = key else {
            self.collections.remove(namespace);
            return;
        };
        if let Some(entries) = self.collections.get_mut(namespace) {
            // A command shape matches both Stable API modes, and removes
            // inactive entries as well as active choices.
            // Lookup shares plans by effective locale. A targeted clear
            // uses the collation supplied when the plan was recorded.
            entries.retain(|other, entry| {
                let supplied = if entry.inherited {
                    None
                } else {
                    other.collation.as_ref()
                };
                other.predicate != key.predicate
                    || supplied != key.collation.as_ref()
                    || other.fields != key.fields
                    || other.reverse != key.reverse
                    || other.sort != key.sort
            });
            if entries.is_empty() {
                self.collections.remove(namespace);
            }
        }
    }

    pub fn invalidate(&mut self, change: &Invalidation) {
        if let Invalidation::Command(command) = change {
            command.apply(self);
            return;
        }
        self.epoch = Arc::new((*self.epoch).clone());
        Self::invalidate_namespaces(&mut self.collections, change);
        // Building, dropping or hiding an index invalidates the plans, but
        // leaves the allowed names and key patterns on this collection.
        if !matches!(change, Invalidation::Collection(..)) {
            Self::invalidate_namespaces(Arc::make_mut(&mut self.epoch), change);
        }
    }

    fn invalidate_namespaces<T>(items: &mut HashMap<Namespace, T>, change: &Invalidation) {
        if let Invalidation::Rename(database, source, target) = change {
            items.retain(|namespace, _| {
                namespace.database != *database || namespace.collection != *target
            });
            let sources: Vec<_> = items
                .keys()
                .filter(|namespace| {
                    namespace.database == *database && namespace.collection == *source
                })
                .cloned()
                .collect();
            for namespace in sources {
                let entries = items.remove(&namespace).unwrap();
                items.insert(
                    Namespace {
                        collection: target.clone(),
                        ..namespace
                    },
                    entries,
                );
            }
            return;
        }
        items.retain(|namespace, _| match change {
            Invalidation::Database(database) => namespace.database != *database,
            Invalidation::Collection(database, collection)
            | Invalidation::Drop(database, collection) => {
                namespace.database != *database || namespace.collection != *collection
            }
            Invalidation::Rename(..) | Invalidation::Command(..) => unreachable!(),
        });
    }
}

/// An old catalog snapshot cannot consume or repopulate the cache after a
/// concurrent clear or DDL invalidation. An epoch change only disables caching
/// for that transaction; its query can still finish from its native snapshot.
pub(crate) struct Access<'a> {
    cache: MutexGuard<'a, Cache>,
    epoch: Arc<filters::Snapshot>,
}

impl<'a> Access<'a> {
    pub fn new(cache: MutexGuard<'a, Cache>, epoch: Arc<filters::Snapshot>) -> Self {
        Self { cache, epoch }
    }

    fn current(&self) -> bool {
        Arc::ptr_eq(&self.epoch, &self.cache.epoch)
    }

    pub fn get(&mut self, namespace: &Namespace, key: &Key) -> Option<Plan> {
        self.current()
            .then(|| self.cache.get(namespace, key))
            .flatten()
    }

    pub fn record(&mut self, namespace: Namespace, key: Key, plan: Plan) {
        if self.current() {
            self.cache.record(namespace, key, plan);
        }
    }

    pub fn record_trial(
        &mut self,
        namespace: Namespace,
        key: Key,
        plan: Plan,
        info: Arc<stats::Info>,
    ) {
        if self.current() {
            self.cache.record_with_info(namespace, key, plan, info);
        }
    }

    pub fn deactivate(&mut self, namespace: &Namespace, key: &Key) {
        if self.current() {
            self.cache.deactivate(namespace, key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    fn namespace(collection: &str) -> Namespace {
        Namespace {
            database: "cache".into(),
            collection: collection.into(),
            generation: [1; 12],
        }
    }

    fn key(field: &str) -> Key {
        Key::new(
            &Query::parse(&doc! {field: 1}).unwrap(),
            Vec::new(),
            None,
            false,
        )
        .unwrap()
    }

    #[test]
    fn clear_matches_reference_shape_groups_and_preserves_other_collections() {
        use crate::plan_cache_clear::Selection;
        use crate::projection::Projection;
        let filter = doc! {"$and": [
            {"$or": [{"_id": {"$gte": 1, "$lt": 151}}, {"_id": {"$gte": 152, "$lt": 301}}]},
            {"_id": {"$lte": 300}}
        ]};
        let query = Query::parse(&filter).unwrap();
        let commands = [
            (doc! {}, None),
            (doc! {"query": &filter}, Some((None, 0))),
            (
                doc! {"query": &filter, "projection": {"renamed": "$value"}},
                Some((None, 1)),
            ),
            (
                doc! {"query": &filter, "sort": {"_id": 1}},
                Some((Some(false), 0)),
            ),
            (
                doc! {"query": &filter, "sort": {"_id": -1}, "projection": {"value": 1}},
                Some((Some(true), 1)),
            ),
            (
                doc! {"query": &filter, "collation": {"locale": "simple"}},
                Some((None, 0)),
            ),
            (doc! {"query": &filter, "unknown": 1}, Some((None, 0))),
            (
                doc! {"query": &filter, "sort": {"$natural": 1}},
                Some((None, 0)),
            ),
            (
                doc! {"query": &filter, "sort": {"$natural": -1}},
                Some((None, 0)),
            ),
            (doc! {"query": &filter, "sort": []}, Some((None, 0))),
            (
                doc! {"query": &filter, "collation": {"locale": "simple", "strength": 3}},
                Some((None, 0)),
            ),
        ];
        let projections = [
            doc! {},
            doc! {"value": 1},
            doc! {"constant": {"$literal": 1}},
        ];
        let keys: Vec<_> = [None, Some(false), Some(true)]
            .into_iter()
            .flat_map(|reverse| {
                projections
                    .iter()
                    .enumerate()
                    .flat_map(|(index, projection)| {
                        [false, true].map(|strict| {
                            (
                                reverse,
                                index,
                                Key::new(
                                    &query,
                                    Projection::parse(projection).unwrap().cache_fields(),
                                    reverse,
                                    strict,
                                )
                                .unwrap(),
                            )
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let ns = namespace("rows");
        let other = namespace("other");
        // The pinned reference contains 18 active entries. Repeat with inactive
        // entries too: neither activity nor apiStrict restricts removal.
        for active in [false, true] {
            for (command, removed) in &commands {
                let mut cache = Cache::default();
                for (_, _, key) in &keys {
                    for target in [&ns, &other] {
                        let plan = Plan {
                            index: 0,
                            works: 101,
                        };
                        cache.record(target.clone(), key.clone(), plan);
                        if active {
                            cache.record(target.clone(), key.clone(), plan);
                        }
                    }
                }
                match Selection::parse(command, &crate::expression::Context::default()).unwrap() {
                    Selection::All => cache.clear(&ns, None),
                    Selection::Shape(key) => cache.clear(&ns, Some(&key)),
                }
                assert_eq!(cache.collections[&other].len(), 18);
                assert_eq!(
                    cache.collections.get(&ns).map_or(0, HashMap::len),
                    if removed.is_none() { 0 } else { 16 }
                );
                for (reverse, index, key) in &keys {
                    let present = cache
                        .collections
                        .get(&ns)
                        .is_some_and(|entries| entries.contains_key(key));
                    assert_eq!(
                        present,
                        removed.is_some_and(|target| target != (*reverse, *index)),
                        "{command:?} {key:?}"
                    );
                }
            }
        }
        for sort in [doc! {"value":1}, doc! {"_id":1,"value":1}] {
            assert!(matches!(
                Selection::parse(
                    &doc! {"query": &filter,"sort":sort},
                    &crate::expression::Context::default()
                )
                .unwrap(),
                Selection::Shape(key) if !key.sort.is_empty()
            ));
        }
    }

    #[test]
    fn projection_dependency_groups_match_reference_cache_keys() {
        let query = Query::parse(&doc! {"items": 2}).unwrap();
        let projections = [
            doc! {},
            doc! {},
            doc! {"_id":1},
            doc! {"value":1},
            doc! {"value":1,"_id":0},
            doc! {"items":1,"value":1},
            doc! {"value":1,"items":1},
            doc! {"copy":"$value"},
            doc! {"copy":{"$literal":1}},
            doc! {"copy":"$$ROOT"},
            doc! {"items":0},
            doc! {"items":{"$slice":1}},
            doc! {"items":{"$elemMatch":{"$gte":2}}},
            doc! {"items.$":1},
        ];
        let groups = [0, 0, 1, 2, 3, 4, 4, 2, 1, 0, 0, 0, 0, 0];
        let keys: Vec<_> = projections
            .iter()
            .map(|projection| {
                Key::new(
                    &query,
                    crate::projection::Projection::parse(projection)
                        .unwrap()
                        .cache_fields(),
                    None,
                    false,
                )
                .unwrap()
            })
            .collect();
        for (left, key) in keys.iter().enumerate() {
            for (right, other) in keys.iter().enumerate() {
                assert_eq!(
                    key == other,
                    groups[left] == groups[right],
                    "projection {left} vs {right}"
                );
            }
        }
        assert_ne!(keys[0], Key::new(&query, Vec::new(), None, true).unwrap());
        assert_ne!(
            keys[0],
            Key::new(&query, Vec::new(), Some(false), false).unwrap()
        );
    }

    #[test]
    fn promotion_matches_reference_limit_changes_and_replanning_discards_active_state() {
        let mut cache = Cache::default();
        let ns = namespace("rows");
        let key = key("value");
        // Pinned 8.0.38: first limit 1, then ten limit 150 requests, then 1/17.
        // Both limits share the classic shape. An active hit does not replace
        // its decision budget with the work consumed by the current request.
        let expected = [
            (1, false),
            (2, false),
            (4, false),
            (8, false),
            (16, false),
            (32, false),
            (64, false),
            (128, false),
            (101, true),
            (101, true),
            (101, true),
            (101, true),
            (101, true),
        ];
        for (limit, (works, active)) in [1, 150, 150, 150, 150, 150, 150, 150, 150, 150, 150, 1, 17]
            .into_iter()
            .zip(expected)
        {
            if cache.get(&ns, &key).is_none() {
                cache.record(
                    ns.clone(),
                    key.clone(),
                    Plan {
                        index: 1,
                        works: limit.min(101),
                    },
                );
            }
            let entry = &cache.collections[&ns][&key];
            assert_eq!((entry.plan.works, entry.active), (works, active));
        }
        cache.deactivate(&ns, &key);
        cache.record(
            ns.clone(),
            key.clone(),
            Plan {
                index: 0,
                works: 300,
            },
        );
        assert!(cache.get(&ns, &key).is_none());
        assert_eq!(cache.collections[&ns][&key].plan.works, 202);
        cache.record(
            ns.clone(),
            key.clone(),
            Plan {
                index: 0,
                works: 150,
            },
        );
        assert_eq!(
            cache.get(&ns, &key),
            Some(Plan {
                index: 0,
                works: 150
            })
        );
    }

    #[test]
    fn lru_is_per_collection_and_ddl_invalidation_releases_namespaces() {
        let mut cache = Cache {
            capacity: 2,
            ..Cache::default()
        };
        let ns = namespace("rows");
        let plan = Plan { index: 0, works: 1 };
        for name in ["a", "b"] {
            cache.record(ns.clone(), key(name), plan);
        }
        cache.get(&ns, &key("a"));
        cache.record(ns.clone(), key("c"), plan);
        assert!(!cache.collections[&ns].contains_key(&key("b")));
        cache.record(namespace("other"), key("a"), plan);
        cache.invalidate(&Invalidation::Collection("cache".into(), "rows".into()));
        assert_eq!(cache.collections.len(), 1);
        cache.invalidate(&Invalidation::Database("cache".into()));
        assert!(cache.collections.is_empty());
    }
}
