//! Diagnostic rows for classic plans retained by Mako. Shape and solution
//! identifiers describe the local planner. They are opaque to clients.
use super::{Access, Entry, Key, Plan};
use crate::{
    catalog::{Snapshot, SnapshotWriter},
    error::{Error, Result},
    storage::DocumentTransaction,
};
use bson::{doc, Bson, Document};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

// Diagnostic data must never prevent planning or turn a small cache entry
// into an unbounded copy of a client command. Omit the optional details
// under pressure and keep the plan itself available.
const ENTRY_BYTES: usize = 64 * 1024;
const TOTAL_BYTES: usize = 64 * 1024 * 1024;
static RETAINED: AtomicUsize = AtomicUsize::new(0);
struct Details(Box<[u8]>);

impl Details {
    fn retain(doc: &Document) -> Option<Self> {
        let bytes = crate::codec::encode(doc).ok()?;
        if bytes.len() > ENTRY_BYTES {
            return None;
        }
        RETAINED
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(bytes.len())
                    .filter(|&next| next <= TOTAL_BYTES)
            })
            .ok()?;
        Some(Self(bytes.into_boxed_slice()))
    }
}

impl Drop for Details {
    fn drop(&mut self) {
        RETAINED.fetch_sub(self.0.len(), Ordering::Relaxed);
    }
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

pub(crate) struct Info {
    shape: u32,
    key: u32,
    created: bson::DateTime,
    estimate: i64,
    details: Option<Details>,
}

impl Info {
    pub(super) fn new(key: &Key, details: Option<Document>) -> Arc<Self> {
        let details = details.as_ref().and_then(Details::retain);
        let bytes = std::mem::size_of::<Entry>()
            + std::mem::size_of::<Self>()
            + std::mem::size_of::<Key>()
            + key.predicate.len()
            + key.collation.as_deref().map_or(0, <[u8]>::len)
            + key.fields.iter().map(|f| f.as_bytes().len()).sum::<usize>()
            + details.as_ref().map_or(0, |d| d.0.len());
        Arc::new(Self {
            shape: hash((
                &key.predicate,
                &key.fields,
                key.reverse,
                &key.sort,
                &key.collation,
            )) as u32,
            key: hash(key) as u32,
            created: bson::DateTime::now(),
            estimate: bytes as i64,
            details,
        })
    }

    fn row(&self, active: bool, plan: Plan, host: &str, filtered: bool) -> Result<Document> {
        let shape = format!("{:08X}", self.shape);
        let mut row = doc! {
            "version":"1","queryHash":&shape,"planCacheShapeHash":&shape,
            "planCacheKey":format!("{:08X}",self.key),"isActive":active,
            "works":plan.works as i64,"worksType":"works","timeOfCreation":self.created,
        };
        if let Some(details) = &self.details {
            row.extend(crate::codec::decode(&details.0)?);
        }
        row.extend(
            doc! {"indexFilterSet":filtered,"estimatedSizeBytes":self.estimate,
            "solutionHash":hash((self.key,plan.index)) as i64,"host":host},
        );
        Ok(row)
    }
}

impl Access<'_> {
    fn entries(&self, namespace: &super::Namespace) -> Vec<Entry> {
        if !self.current() {
            return Vec::new();
        }
        self.cache
            .collections
            .get(namespace)
            .into_iter()
            .flat_map(|entries| entries.values())
            .cloned()
            .collect()
    }
}

pub(crate) fn snapshot(
    tx: &mut DocumentTransaction<'_>,
    database: &str,
    collection: &str,
) -> Result<Snapshot> {
    let namespace = tx
        .plan_cache_namespace(database, collection)?
        .ok_or_else(|| {
            Error::new(
                50933,
                "Location50933",
                format!("collection '{database}.{collection}' does not exist"),
            )
        })?;
    let operation = crate::operation::registry()?;
    // Do not hold the cache mutex during file I/O or BSON encoding.
    let entries = tx.plan_cache()?.entries(&namespace);
    let mut writer = SnapshotWriter::new()?;
    for entry in entries {
        crate::session_cache::check_interrupt()?;
        writer.push(&entry.info.row(
            entry.active,
            entry.plan,
            operation.host(),
            entry.filtered,
        )?)?;
    }
    writer.finish()
}

pub(crate) struct Trial {
    pub score: f64,
    pub works: usize,
    pub returned: usize,
    pub fetched: usize,
    pub keys: usize,
    pub branches: usize,
    pub reversed: bool,
    pub sorted: bool,
}

fn origin() -> Option<Document> {
    let command = crate::operation::current_command()?;
    let mut budget = ENTRY_BYTES;
    for name in ["filter", "sort", "projection", "pipeline"] {
        if let Some(value) = command.get(name) {
            budget = budget.checked_sub(crate::codec::value_size(value).ok()?)?;
        }
    }
    let (query, sort, projection) = if command.contains_key("find") {
        let field = |name| command.get_document(name).cloned().unwrap_or_default();
        (field("filter"), field("sort"), field("projection"))
    } else if let Ok(stages) = command.get_array("pipeline") {
        let mut query = Document::new();
        let mut sort = Document::new();
        let mut projection = Document::new();
        for stage in stages {
            let stage = stage.as_document()?;
            if let Ok(filter) = stage.get_document("$match") {
                query = filter.clone();
            } else if let Ok(pattern) = stage.get_document("$sort") {
                sort = pattern.clone();
            } else if let Ok(fields) = stage.get_document("$project") {
                let mut id = None;
                let mut include = false;
                for (name, value) in fields {
                    let parsed =
                        if matches!(value, Bson::Boolean(_)) || crate::compare::rank(value) == 10 {
                            Bson::Boolean(crate::operation_command::truthy(value).ok()?)
                        } else {
                            value.clone()
                        };
                    if name == "_id" {
                        id = Some(parsed);
                    } else {
                        include |= parsed != Bson::Boolean(false);
                        projection.insert(name.clone(), parsed);
                    }
                }
                if let Some(id) = id.or_else(|| include.then_some(Bson::Boolean(true))) {
                    projection.insert("_id", id);
                }
            } else if !stage.contains_key("$skip") && !stage.contains_key("$limit") {
                break;
            }
        }
        (query, sort, projection)
    } else {
        return None;
    };
    let mut origin = doc! {"query":query,"sort":sort,"projection":projection};
    if let Some(spec) = crate::collation::current().spec() {
        origin.insert("collation", spec);
    }
    Some(origin)
}

fn access_plan(
    index: Option<&crate::secondary_scan::Index>,
    trial: &Trial,
    projection: &Document,
) -> Document {
    let mut scan = if let Some(index) = index {
        let spec = &index.spec;
        let multikey = crate::write_scan::multikey(index);
        doc! {"stage":"IXSCAN","keyPattern":spec.get_document("key").unwrap(),
        "indexName":spec.get_str("name").unwrap(),"isMultiKey":multikey,
        "isUnique":index.identifier() || spec.get_bool("unique").unwrap_or(false),
        "isSparse":spec.get_bool("sparse").unwrap_or(false),
        "isPartial":spec.contains_key("partialFilterExpression"),"indexVersion":2}
    } else {
        doc! {"stage":"IXSCAN","keyPattern":{"_id":1},"indexName":"_id_",
        "isMultiKey":false,"isUnique":true,"isSparse":false,"isPartial":false,"indexVersion":2}
    };
    scan.insert(
        "direction",
        if trial.reversed {
            "backward"
        } else {
            "forward"
        },
    );
    if trial.branches > 1 {
        scan = doc! {"stage":if trial.sorted {"SORT_MERGE"}else{"OR"},"inputStages":vec![scan;trial.branches]};
    }
    let mut plan = doc! {"stage":"FETCH","inputStage":scan};
    if index.is_some() && trial.sorted {
        plan = doc! {"stage":"SORT","inputStage":plan};
    }
    if !projection.is_empty() {
        let simple = projection
            .values()
            .all(|v| matches!(v, Bson::Boolean(_)) || crate::compare::rank(v) == 10);
        let covered_id = index.is_none()
            && projection.len() == 1
            && projection
                .get("_id")
                .is_some_and(|x| crate::operation_command::truthy(x).unwrap_or(false));
        let stage = if simple && !covered_id {
            "PROJECTION_SIMPLE"
        } else {
            "PROJECTION_DEFAULT"
        };
        plan = doc! {"stage":stage,"transformBy":{},"inputStage":plan};
    }
    plan
}

pub(crate) fn trial_info<'a>(
    key: &Key,
    index_for: impl Fn(usize) -> Option<&'a crate::secondary_scan::Index>,
    winner: usize,
    mut trials: Vec<(usize, Trial)>,
) -> Arc<Info> {
    let Some(origin) = origin() else {
        return Info::new(key, None);
    };
    // Bound description size before duplicating a branch scan in the plan.
    if trials
        .iter()
        .map(|(_, trial)| trial.branches)
        .sum::<usize>()
        > 128
        || trials.iter().any(|(slot, _)| {
            index_for(*slot).is_some_and(|i| {
                crate::codec::encode(&i.spec).map_or(true, |v| v.len() > ENTRY_BYTES / 4)
            })
        })
    {
        return Info::new(key, None);
    }
    let projection = origin.get_document("projection").unwrap();
    trials.sort_by(|(a, left), (b, right)| {
        (*b == winner)
            .cmp(&(*a == winner))
            .then_with(|| right.score.total_cmp(&left.score))
    });
    let mut scores = Vec::new();
    let mut execution = Vec::new();
    let mut plan = None;
    for (position, trial) in trials {
        scores.push(trial.score);
        let mut stage = access_plan(index_for(position), &trial, projection);
        if position == winner {
            plan = Some(stage.clone());
        }
        stage.insert("works", trial.works as i32);
        stage.insert("nReturned", trial.returned as i32);
        execution.push(doc! {
            "nReturned":trial.returned as i32,
            "totalKeysExamined":trial.keys as i32,
            "totalDocsExamined":trial.fetched as i32,
            "executionStages":stage,
        });
    }
    Info::new(
        key,
        plan.map(|plan| {
            doc! {
                "createdFromQuery":origin,"cachedPlan":plan,
                "creationExecStats":execution,"candidatePlanScores":scores,
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_debug_details_preserve_the_cache_entry() {
        let key = Key::new(
            &crate::query::Query::parse(&doc! {"k":1}).unwrap(),
            vec![],
            None,
            false,
        )
        .unwrap();
        let plan = Plan {
            index: 0,
            works: 12,
        };
        let compact = Info::new(&key, Some(doc! {"createdFromQuery":{"query":{"k":1}}}));
        let large = Info::new(
            &key,
            Some(doc! {"createdFromQuery":{"query":{"k":"x".repeat(ENTRY_BYTES)}}}),
        );
        let compact = compact.row(true, plan, "localhost", false).unwrap();
        let large = large.row(true, plan, "localhost", false).unwrap();
        assert!(compact.contains_key("createdFromQuery"));
        assert!(!large.contains_key("createdFromQuery"));
        for name in [
            "queryHash",
            "planCacheShapeHash",
            "planCacheKey",
            "solutionHash",
            "isActive",
            "works",
        ] {
            assert_eq!(compact.get(name), large.get(name));
        }
        assert_eq!(large.get_i64("works"), Ok(12));
        assert!(
            compact.get_i64("estimatedSizeBytes").unwrap()
                > large.get_i64("estimatedSizeBytes").unwrap()
        );
    }
}
