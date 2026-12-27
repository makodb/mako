//! Authorization for the public command surface. New command names fail
//! closed until mapped to the required MongoDB action and resource.
use super::access::Access;
use super::*;

fn on(doc: &Document, field: &str) -> bool {
    doc.get(field)
        .is_some_and(|v| crate::operation_command::truthy(v).unwrap_or(true))
}

impl Access {
    pub fn allows(&self, c: &Document, name: &str, db: &str) -> bool {
        if self.localhost {
            return (db == "admin" && matches!(name, "createUser" | "createRole"))
                || matches!(
                    name,
                    "whatsmyuri"
                        | "logout"
                        | "endSessions"
                        | "replSetGetStatus"
                        | "replSetInitiate"
                        | "replSetGetConfig"
                );
        }
        if self.owner.is_none() {
            return false;
        }
        let coll = c.get_str(name).unwrap_or("");
        let has = |action| self.requirement(db, coll, action);
        let database = |action| self.database(db, action);
        let bypass = on(c, "bypassDocumentValidation");
        match name {
            "whatsmyuri" | "logout" | "startSession" | "endSessions" | "refreshSessions"
            | "killSessions" | "getMore" | "killCursors" | "commitTransaction"
            | "abortTransaction" => true,
            // Per-operation checks on parsed namespace indices precede the
            // first write. Its result cursor contains only write outcomes.
            "bulkWrite" => true,
            "killAllSessions" => self.cluster("killAnySession"),
            "killAllSessionsByPattern" => {
                self.cluster("killAnySession")
                    && (self.cluster("impersonate")
                        || !c.get_array(name).is_ok_and(|patterns| {
                            patterns
                                .iter()
                                .filter_map(Bson::as_document)
                                .any(|doc| doc.contains_key("users") || doc.contains_key("roles"))
                        }))
            }
            "refreshLogicalSessionCacheNow" => self.cluster("internal"),
            "listDatabases" => {
                c.get_bool("authorizedDatabases") != Ok(false) || self.cluster("listDatabases")
            }
            "listCollections" => {
                database("listCollections")
                    || (c.get_bool("authorizedCollections") == Ok(true)
                        && c.get_bool("nameOnly") == Ok(true)
                        && self
                            .inherited
                            .grants
                            .iter()
                            .any(|grant| grant.resource.matches_db(db)))
            }
            "find" | "distinct" | "count" => has("find"),
            "mapReduce" | "mapreduce" => {
                use crate::document::map_reduce::{Mode, Output};
                has("find")
                    && c.get("out")
                        .is_some_and(|out| match Output::parse(out, db) {
                            Ok(Output::Inline) => true,
                            Ok(Output::Collection { db, coll, mode, .. }) => {
                                self.write(db, coll, "insert", false, bypass)
                                    && self.ns(
                                        db,
                                        coll,
                                        if mode == Mode::Replace {
                                            "remove"
                                        } else {
                                            "update"
                                        },
                                    )
                            }
                            Err(_) => false,
                        })
            }
            "applyOps" => self.cluster("applyOps") && self.apply_entries(c, bypass, 0),
            "insert" => self.write(db, coll, "insert", false, bypass),
            "update" => {
                let upsert = c.get_array("updates").is_ok_and(|ops| {
                    ops.iter()
                        .any(|op| op.as_document().is_some_and(|d| on(d, "upsert")))
                });
                self.write(db, coll, "update", upsert, bypass)
            }
            "delete" => has("remove"),
            "findAndModify" | "findandmodify" => {
                let kind = if on(c, "remove") { "delete" } else { "update" };
                has("find") && self.write(db, coll, kind, on(c, "upsert"), bypass)
            }
            "explain" => c.get_document(name).is_ok_and(|inner| {
                let Ok(inner_name) = crate::command::command_name(inner) else {
                    return false;
                };
                matches!(
                    inner_name,
                    "find"
                        | "count"
                        | "distinct"
                        | "aggregate"
                        | "mapReduce"
                        | "mapreduce"
                        | "update"
                        | "delete"
                        | "findAndModify"
                        | "findandmodify"
                ) && inner.get_str("$db").map_or(true, |target| target == db)
                    && self.allows(inner, inner_name, db)
            }),
            "aggregate" => self.aggregate(c, db, bypass),
            "create" | "collMod" => {
                if name == "collMod" {
                    has("collMod")
                } else {
                    has("createCollection")
                        || (!c.contains_key("viewOn") && !on(c, "capped") && has("insert"))
                }
            }
            "drop" => has("dropCollection"),
            "dropDatabase" | "dbHash" | "dbStats" => database(name),
            "dropIndexes" | "deleteIndexes" => has("dropIndex"),
            "createIndexes" | "setIndexCommitQuorum" => has("createIndex"),
            "autoCompact" => self.cluster("compact"),
            "listIndexes"
            | "reIndex"
            | "validate"
            | "compact"
            | "collStats"
            | "convertToCapped"
            | "analyze"
            | "compactStructuredEncryptionData"
            | "cleanupStructuredEncryptionData" => has(name),
            "configureQueryAnalyzer" => coll
                .split_once('.')
                .is_some_and(|(database, collection)| self.requirement(database, collection, name)),
            "createSearchIndexes"
            | "updateSearchIndex"
            | "dropSearchIndex"
            | "listSearchIndexes" => has(name),
            "features" => !on(c, "oidReset") || self.cluster("oidReset"),
            "connPoolSync" => self.cluster("connPoolSync"),
            "listDatabasesForAllTenants" => self.cluster("internal"),
            "dbCheck" => {
                crate::distinct::help_requested(c).unwrap_or(false)
                    || self.inherited.grants.iter().any(|g| {
                        matches!(g.resource, super::privilege::Resource::Any) && g.allows(name)
                    })
            }
            "getChangeStreamState" | "setChangeStreamState" => self.cluster(name),
            "setProfilingFilterGlobally" => self.database("", "enableProfiler"),
            "autoSplitVector" => self.cluster("splitVector"),
            "untrackUnshardedCollection" => self.cluster("internal"),
            "recreateRangeDeletionTasks" => has("internal"),
            "resetPlacementHistory" => database("moveChunk"),
            "splitVector" | "checkShardingIndex" => coll.split_once('.').is_some_and(|(db, c)| {
                self.requirement(
                    db,
                    c,
                    if name == "checkShardingIndex" {
                        "find"
                    } else {
                        name
                    },
                )
            }),
            "renameCollection" => self.rename(c),
            "cloneCollectionAsCapped" => c.get_str("toCollection").is_ok_and(|dest| {
                has("find")
                    && self.requirement(db, dest, "insert")
                    && self.requirement(db, dest, "createCollection")
            }),
            "profile" => {
                database("enableProfiler")
                    || (crate::key::numeric_i64(&c[name]).ok() == Some(Some(-1))
                        && self.ns(db, "system.profile", "find"))
            }
            "planCacheClear" => has("planCacheWrite"),
            "planCacheListFilters" | "planCacheClearFilters" | "planCacheSetFilter" => {
                has("planCacheIndexFilter")
            }
            "currentOp" => on(c, "$ownOps") || self.cluster("inprog"),
            "killOp" => self.cluster("killop"),
            "isdbgrid" if crate::router::active() => true,
            "checkMetadataConsistency" if crate::router::active() => {
                self.cluster(name)
                    || (db != "admin"
                        && if coll.is_empty() || coll.starts_with("$cmd.") {
                            database(name)
                        } else {
                            has(name)
                        })
            }
            "listShards" | "listshards" => self.cluster("listShards"),
            "addShard" | "addshard" => self.cluster("addShard"),
            "netstat" => self.cluster("netstat"),
            "enableSharding" | "enablesharding" => self.database(coll, "enableSharding"),
            "getDatabaseVersion" => self.database(coll, name),
            "split"
            | "mergeChunks"
            | "mergeAllChunksOnShard"
            | "repairShardedCollectionChunksHistory"
            | "clearJumboFlag"
            | "configureCollectionBalancing"
                if crate::router::active() =>
            {
                let action = if name == "clearJumboFlag" {
                    name
                } else {
                    "splitChunk"
                };
                coll.split_once('.')
                    .is_some_and(|(db, c)| self.requirement(db, c, action))
            }
            "shardCollection" | "shardcollection" | "balancerCollectionStatus" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, "enableSharding")),
            // The 8.0.40 access rule protects the sampled field values.
            "analyzeShardKey" => coll.split_once('.').is_some_and(|(db, c)| {
                self.requirement(db, c, name) && self.requirement(db, c, "find")
            }),
            "refineCollectionShardKey" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, name)),
            "getShardVersion" => coll.split_once('.').map_or_else(
                || self.database(coll, name),
                |(db, c)| self.requirement(db, c, name),
            ),
            "balancerStatus" => self.ns("config", "settings", "find"),
            "addShardToZone" | "removeShardFromZone" => {
                self.cluster("enableSharding")
                    || (self.ns("config", "shards", "update")
                        && (name == "addShardToZone" || self.ns("config", "tags", "find")))
            }
            "updateZoneKeyRange" => {
                self.cluster("enableSharding")
                    || (self.ns("config", "shards", "find")
                        && ["find", "update", "remove"]
                            .iter()
                            .all(|action| self.ns("config", "tags", action)))
            }
            "setAllowMigrations" | "moveChunk" | "movechunk" | "moveRange" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, "moveChunk")),
            "moveCollection" | "abortMoveCollection" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, "moveCollection")),
            "unshardCollection" | "abortUnshardCollection" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, "unshardCollection")),
            "reshardCollection"
            | "abortReshardCollection"
            | "cleanupReshardCollection"
            | "commitReshardCollection" => coll
                .split_once('.')
                .is_some_and(|(db, c)| self.requirement(db, c, "reshardCollection")),
            "removeShard" | "removeshard" => self.cluster("removeShard"),
            "balancerStart" | "balancerStop" => self.ns("config", "settings", "update"),
            "movePrimary" | "moveprimary" | "changePrimary" => self.database(coll, "moveChunk"),
            "transitionFromDedicatedConfigServer"
            | "transitionToDedicatedConfigServer"
            | "flushRouterConfig" => self.cluster(name),
            "setQuerySettings" | "removeQuerySettings" => self.cluster("querySettings"),
            "getLog"
            | "logRotate"
            | "dropConnections"
            | "hostInfo"
            | "serverStatus"
            | "getCmdLineOpts"
            | "getParameter"
            | "setParameter"
            | "shutdown"
            | "fsync"
            | "rotateCertificates"
            | "getClusterParameter"
            | "setClusterParameter"
            | "top"
            | "invalidateUserCache"
            | "setFeatureCompatibilityVersion"
            | "getDefaultRWConcern"
            | "setDefaultRWConcern"
            | "setUserWriteBlockMode"
            | "shardingState"
            | "cleanupOrphaned"
            | "getShardMap"
            | "replSetGetStatus"
            | "replSetGetConfig"
            | "replSetConfigure"
            | "replSetResizeOplog"
            | "appendOplogNote" => self.cluster(name),
            "fsyncUnlock" => self.cluster("unlock") || self.cluster("fsyncUnlock"),
            "replSetInitiate" | "replSetReconfig" => self.cluster("replSetConfigure"),
            "replSetStepDown"
            | "replSetStepUp"
            | "replSetFreeze"
            | "replSetSyncFrom"
            | "replSetMaintenance"
            | "replSetAbortPrimaryCatchUp" => self.cluster("replSetStateChange"),
            "validateDBMetadata" => self.cluster("validate") || self.database("admin", "validate"),
            _ if COMMANDS.contains(&name) => self.manage(c, name, db),
            _ => false,
        }
    }

    // Checking every target before applying the first entry prevents a
    // forbidden operation at the end of a batch from causing a partial write.
    fn apply_entries(&self, c: &Document, bypass: bool, depth: usize) -> bool {
        if depth > 10 {
            return false;
        }
        let Ok(ops) = c.get_array("applyOps") else {
            return false;
        };
        if ops.is_empty() {
            return self.cluster("internal");
        }
        let upsert = c.get_bool("alwaysUpsert").unwrap_or(true);
        ops.iter().all(|entry| {
            let Some(entry) = entry.as_document() else {
                return false;
            };
            let (Ok(kind), Ok(ns)) = (entry.get_str("op"), entry.get_str("ns")) else {
                return false;
            };
            if entry.contains_key("ui") && !self.cluster("useUUID") {
                return false;
            }
            if kind == "n" {
                return self.cluster("appendOplogNote");
            }
            let Some((db, coll)) = ns.split_once('.') else {
                return false;
            };
            match kind {
                "i" => self.write(db, coll, "insert", false, bypass),
                "u" => self.write(db, coll, "update", upsert || on(entry, "b"), bypass),
                "d" => self.write(db, coll, "delete", false, bypass),
                "c" => {
                    let Ok(body) = entry.get_document("o") else {
                        return false;
                    };
                    let Ok(action) = crate::command::command_name(body) else {
                        return false;
                    };
                    if entry.contains_key("ui") && !self.cluster("forceUUID") {
                        return false;
                    }
                    match action {
                        "applyOps" => self.apply_entries(body, bypass, depth + 1),
                        "create" | "drop" | "dropDatabase" | "dropIndexes" | "deleteIndexes"
                        | "createIndexes" | "collMod" | "renameCollection" => {
                            self.allows(body, action, db)
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        })
    }

    pub(super) fn write(
        &self,
        db: &str,
        coll: &str,
        kind: &str,
        upsert: bool,
        bypass: bool,
    ) -> bool {
        let action = match kind {
            "insert" => "insert",
            "delete" => "remove",
            "update" => "update",
            _ => return false,
        };
        self.requirement(db, coll, action)
            && (!upsert || self.ns(db, coll, "insert"))
            && (!bypass || kind == "delete" || self.ns(db, coll, "bypassDocumentValidation"))
    }

    fn rename(&self, c: &Document) -> bool {
        let Some((src, from)) = c
            .get_str("renameCollection")
            .ok()
            .and_then(|v| v.split_once('.'))
        else {
            return false;
        };
        let Some((dst, to)) = c.get_str("to").ok().and_then(|v| v.split_once('.')) else {
            return false;
        };
        if on(c, "dropTarget") && !self.requirement(dst, to, "dropCollection") {
            return false;
        }
        if src == dst
            && !from.starts_with("system.")
            && !to.starts_with("system.")
            && self.database(src, "renameCollectionSameDB")
        {
            // A collection cannot be moved from a namespace the actor
            // cannot read to one the actor can read.
            return !self.ns(dst, to, "find") || self.ns(src, from, "find");
        }
        self.requirement(src, from, "find")
            && self.requirement(src, from, "dropCollection")
            && self.requirement(dst, to, "insert")
            && self.requirement(dst, to, "createIndex")
    }
}
