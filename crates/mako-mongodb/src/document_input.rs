//! Collectionless and diagnostic inputs are shared between ordinary
//! cursors and read-only explain. Open snapshots only on first demand.
use super::*;
use crate::expression_value::Value;

impl DocumentInput {
    pub(super) fn open_statistics(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        db: &str,
        name: &str,
    ) -> Result<()> {
        if let Self::Statistics(stage) = self {
            let row = std::mem::take(stage).read(store, worker, db, name)?;
            *self = Self::Single(Some(row));
        } else if let Self::ShardedDistribution = self {
            *self = Self::Snapshot(Box::new(store.sharded_distribution(worker)?));
        }
        Ok(())
    }

    pub(super) fn open_catalog(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        db: &str,
    ) -> Result<()> {
        let snapshot = match self {
            Self::ClusterCatalog(stage) => stage.open(tx, db)?,
            Self::SampledQueries(ns) => tx.sampled_queries(ns.as_deref())?,
            Self::ListCatalog(name) => crate::storage::list_catalog::open(tx, db, name.as_ref())?,
            Self::CollectionStats(kind, collection) => kind.open(tx, db, collection)?,
            _ => return Ok(()),
        };
        *self = Self::Snapshot(Box::new(snapshot));
        Ok(())
    }

    pub(super) fn next(&mut self) -> Result<Option<Value>> {
        match self {
            Self::Snapshot(snapshot) => snapshot
                .page(1)?
                .0
                .pop()
                .map(Value::from_document)
                .transpose(),
            Self::Single(value) => Ok(value.take()),
            Self::QuerySettings(settings) => settings.next(),
            Self::Sessions(sessions) => sessions.next(),
            _ => unreachable!("diagnostic source opened before paging"),
        }
    }

    pub(super) fn describe(&self, request: &crate::explain::Request) -> Result<Document> {
        let first = request.command.get_array("pipeline").unwrap()[0]
            .as_document()
            .unwrap();
        Ok(match self {
            Self::Single(Some(_)) => doc! {"$queue":[{}]},
            Self::QuerySettings(_) | Self::ShardedDistribution | Self::SampledQueries(_) => {
                first.clone()
            }
            Self::Single(None) => {
                if let Ok(options) = first.get_document("$queryStats") {
                    let mut spec = Document::new();
                    if let Ok(t) = options.get_document("transformIdentifiers") {
                        spec.insert(
                            "transformIdentifiers",
                            doc! {"algorithm":&t["algorithm"],"hmacKey":&t["hmacKey"]},
                        );
                    }
                    doc! {"$queryStats":spec}
                } else {
                    first.clone()
                }
            }
            Self::ListCatalog(_) => doc! {"$listCatalog":{}},
            Self::CollectionStats(crate::collection_source::Kind::Index, _) => {
                doc! {"$indexStats":{}}
            }
            Self::CollectionStats(crate::collection_source::Kind::PlanCache, _) => {
                doc! {"$planCacheStats":{"allHosts":false}}
            }
            Self::Statistics(stage) => stage.describe(first.get_document("$collStats").unwrap()),
            Self::Sessions(_) => sessions(first.get_document("$listLocalSessions").unwrap()),
            Self::ClusterCatalog(_) => {
                return Err(Error::unsupported(
                    "explain for $listClusterCatalog is not implemented",
                ))
            }
            Self::Snapshot(_) => unreachable!("describe sources before opening them"),
        })
    }
}

fn sessions(options: &Document) -> Document {
    let all = options.get_bool("allUsers").unwrap_or(false);
    let mut spec = doc! {"allUsers":all};
    let requested = options.get_array("users").ok();
    let mut users: Vec<_> = requested
        .into_iter()
        .flatten()
        .map(|entry| {
            let user = entry.as_document().unwrap();
            doc! {"user":&user["user"],"db":&user["db"]}
        })
        .collect();
    if !all && users.is_empty() {
        users.push(match crate::authorization::access::owner() {
            Some(owner) => doc! {"user":owner.name.name,"db":owner.name.db},
            None => doc! {"user":"","db":""},
        });
    }
    if requested.is_some() || !users.is_empty() {
        spec.insert("users", users);
    }
    doc! {"$listLocalSessions":spec}
}

pub(super) fn current_op(request: &crate::explain::Request) -> Document {
    let original = request.command.get_array("pipeline").unwrap()[0]
        .as_document()
        .unwrap()
        .get_document("$currentOp")
        .unwrap();
    let mut options = Document::new();
    for name in [
        "idleConnections",
        "idleSessions",
        "allUsers",
        "localOps",
        "truncateOps",
        "idleCursors",
        "backtrace",
        "targetAllNodes",
    ] {
        if let Some(value) = original.get(name) {
            options.insert(name, value);
        }
    }
    doc! {"$currentOp":options}
}
