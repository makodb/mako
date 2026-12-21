//! Router visibility and metadata. The original list predates the contract.
//! Apply reviewed scope rules here so admission and listing agree.
//! The listing intersects this set with implemented commands.
use bson::{doc, Document};

pub(super) const ROUTER_NAMES: &[&str] = &[
    "_clusterQueryWithoutShardKey",
    "_clusterWriteWithoutShardKey",
    "_isSelf",
    "_killOperations",
    "_mergeAuthzCollections",
    "abortMoveCollection",
    "abortReshardCollection",
    "abortTransaction",
    "abortUnshardCollection",
    "addShard",
    "addShardToZone",
    "aggregate",
    "analyze",
    "analyzeShardKey",
    "appendOplogNote",
    "authenticate",
    "autoSplitVector",
    "balancerCollectionStatus",
    "balancerStart",
    "balancerStatus",
    "balancerStop",
    "buildInfo",
    "bulkWrite",
    "changePrimary",
    "checkMetadataConsistency",
    "cleanupReshardCollection",
    "cleanupStructuredEncryptionData",
    "clearJumboFlag",
    "collMod",
    "collStats",
    "commitReshardCollection",
    "commitTransaction",
    "compact",
    "compactStructuredEncryptionData",
    "configureCollectionBalancing",
    "configureQueryAnalyzer",
    "connPoolStats",
    "connPoolSync",
    "connectionStatus",
    "convertToCapped",
    "coordinateCommitTransaction",
    "count",
    "create",
    "createIndexes",
    "createRole",
    "createSearchIndexes",
    "createUser",
    "currentOp",
    "dataSize",
    "dbStats",
    "delete",
    "distinct",
    "drop",
    "dropAllRolesFromDatabase",
    "dropAllUsersFromDatabase",
    "dropConnections",
    "dropDatabase",
    "dropIndexes",
    "dropRole",
    "dropSearchIndex",
    "dropUser",
    "enableSharding",
    "endSessions",
    "explain",
    "features",
    "filemd5",
    "find",
    "findAndModify",
    "flushRouterConfig",
    "fsync",
    "fsyncUnlock",
    "getClusterParameter",
    "getCmdLineOpts",
    "getDatabaseVersion",
    "getDefaultRWConcern",
    "getDiagnosticData",
    "getLog",
    "getMore",
    "getParameter",
    "getQueryableEncryptionCountInfo",
    "getShardMap",
    "getShardVersion",
    "grantPrivilegesToRole",
    "grantRolesToRole",
    "grantRolesToUser",
    "hello",
    "hostInfo",
    "insert",
    "invalidateUserCache",
    "isMaster",
    "isdbgrid",
    "killAllSessions",
    "killAllSessionsByPattern",
    "killCursors",
    "killOp",
    "killSessions",
    "listCollections",
    "listCommands",
    "listDatabases",
    "listIndexes",
    "listSearchIndexes",
    "listShards",
    "logRotate",
    "logout",
    "mapReduce",
    "mergeAllChunksOnShard",
    "mergeChunks",
    "moveChunk",
    "moveCollection",
    "movePrimary",
    "moveRange",
    "netstat",
    "ping",
    "planCacheClear",
    "planCacheClearFilters",
    "planCacheListFilters",
    "planCacheSetFilter",
    "profile",
    "recreateRangeDeletionTasks",
    "refineCollectionShardKey",
    "refreshSessions",
    "removeQuerySettings",
    "removeShard",
    "removeShardFromZone",
    "renameCollection",
    "repairShardedCollectionChunksHistory",
    "replSetGetStatus",
    "resetPlacementHistory",
    "reshardCollection",
    "revokePrivilegesFromRole",
    "revokeRolesFromRole",
    "revokeRolesFromUser",
    "rolesInfo",
    "rotateCertificates",
    "rotateFTDC",
    "saslContinue",
    "saslStart",
    "serverStatus",
    "setAllowMigrations",
    "setClusterParameter",
    "setDefaultRWConcern",
    "setFeatureCompatibilityVersion",
    "setIndexCommitQuorum",
    "setParameter",
    "setProfilingFilterGlobally",
    "setQuerySettings",
    "setUserWriteBlockMode",
    "shardCollection",
    "shutdown",
    "split",
    "splitVector",
    "startRecordingTraffic",
    "startSession",
    "stopRecordingTraffic",
    "transitionFromDedicatedConfigServer",
    "transitionToDedicatedConfigServer",
    "unshardCollection",
    "untrackUnshardedCollection",
    "update",
    "updateRole",
    "updateSearchIndex",
    "updateUser",
    "updateZoneKeyRange",
    "usersInfo",
    "validate",
    "validateDBMetadata",
    "waitForFailPoint",
    "whatsmyuri",
];

pub(super) fn recognized(name: &str) -> bool {
    ROUTER_NAMES.binary_search(&name).is_ok()
}

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "isdbgrid"
            | "listShards"
            | "getShardMap"
            | "replSetGetStatus"
            | "transitionFromDedicatedConfigServer"
            | "transitionToDedicatedConfigServer"
            | "enableSharding"
            | "getDatabaseVersion"
            | "getShardVersion"
            | "movePrimary"
            | "changePrimary"
            | "flushRouterConfig"
            | "balancerStatus"
            | "balancerStart"
            | "balancerStop"
            | "shardCollection"
            | "split"
            | "mergeChunks"
            | "mergeAllChunksOnShard"
            | "clearJumboFlag"
            | "refineCollectionShardKey"
            | "addShardToZone"
            | "removeShardFromZone"
            | "updateZoneKeyRange"
            | "balancerCollectionStatus"
            | "configureCollectionBalancing"
            | "setAllowMigrations"
            | "moveChunk"
            | "moveRange"
            | "moveCollection"
            | "removeShard"
            | "unshardCollection"
            | "abortUnshardCollection"
            | "abortMoveCollection"
            | "abortReshardCollection"
            | "cleanupReshardCollection"
            | "commitReshardCollection"
            | "reshardCollection"
            | "checkMetadataConsistency"
            | "recreateRangeDeletionTasks"
            | "repairShardedCollectionChunksHistory"
            | "resetPlacementHistory"
            | "untrackUnshardedCollection"
            | "addShard"
            | "netstat"
    )
}

pub(super) fn help(name: &str) -> Option<&'static str> {
    Some(match name {
        "abortMoveCollection" => "Abort an in-progress move collection operation for this collection.",
        "abortReshardCollection" => "Abort any in-progress resharding operations for this collection.",
        "abortUnshardCollection" => "Abort an in-progress unshard collection operation for this collection.",
        "addShard" => "add a new shard to the system",
        "addShardToZone" => "adds a shard to zone",
        "aggregate" => "Runs the sharded aggregation command. See http://dochub.mongodb.org/core/aggregation for more details.",
        "appendOplogNote" => "Performs a no-op entry on the oplog on each shard",
        "autoSplitVector" => "Returns the split points for a chunk, given a range and the maximum chunk size.",
        "balancerCollectionStatus" | "configureCollectionBalancing" => "command to check whether the chunks of a given collection are in a quiesced state or there are any which need to be moved because of (1) draining shards, (2) zone violation or (3) imbalance between shards",
        "balancerStart" | "balancerStatus" | "balancerStop" => "Starts or stops the sharding balancer.",
        "changePrimary" | "movePrimary" => "Reassigns the primary shard holding all un-sharded collections in the database",
        "checkMetadataConsistency" | "collMod" | "collStats" | "compact" | "convertToCapped" | "coordinateCommitTransaction" | "count" | "create" | "dataSize" | "dbStats" | "drop" | "dropDatabase" | "dropIndexes" | "findAndModify" | "isdbgrid" | "listCollections" | "listDatabases" | "listIndexes" | "renameCollection" | "setAllowMigrations" | "splitVector" | "validate" | "validateDBMetadata" => "no help defined",
        "cleanupReshardCollection" => "Abort and cleanup any in-progress resharding operations for this collection.",
        "clearJumboFlag" => "clears the jumbo flag of the chunk that contains the key\n   { clearJumboFlag : 'alleyinsider.blog.posts' , find : { ts : 1 } }\n",
        "commitReshardCollection" => "Allow a resharding operation in progress to commit as soon as possible. This may mean a longer critical interval during which writes are blocked.",
        "configureQueryAnalyzer" => "Starts or stops collecting metrics about read and write queries against collection.",
        "enableSharding" => "Create a database with the provided options.",
        "fsync" => "invoke fsync on all shards belonging to the cluster",
        "fsyncUnlock" => "invoke fsync unlock on all shards belonging to the cluster",
        "getClusterParameter" => "Refresh and get cached cluster server parameter value from mongos.",
        "getDatabaseVersion" => " example: { getDatabaseVersion : 'foo' } ",
        "getDefaultRWConcern" => "Gets the default read or write concern for a cluster",
        "getMore" => "retrieve more documents for a cursor id",
        "getShardVersion" => " example: { getShardVersion : 'alleyinsider.foo'  } ",
        "hello" | "isMaster" => "Status information for clients negotiating a connection with this server",
        "listShards" => "list all shards of the system",
        "mergeAllChunksOnShard" => "Merge all contiguous chunks on a specific shard\nusage: {mergeAllChunksOnShard: <ns>, shard: <shard>}",
        "mergeChunks" => "Merge Chunks command\nusage: { mergeChunks : <ns>, bounds : [ <min key>, <max key> ] }",
        "moveChunk" => "Example: move chunk that contains the doc {num : 7} to shard001\n  { movechunk : 'test.foo' , find : { num : 7 } , to : 'shard0001' }\nExample: move chunk with lower bound 0 and upper bound 10 to shard001\n  { movechunk : 'test.foo' , bounds : [ { num : 0 } , { num : 10 } ]  , to : 'shard001' }\n",
        "moveCollection" => "Move an unsharded collection from source shard to destination shard.",
        "moveRange" => "Example: move range starting from {num : 7} to shard001 (max bound automatically chosen)\n  { moveRange : 'test.foo' , min : { num : 7 } , to : 'shard0001' }\nExample: move range with lower bound 0 and upper bound 10 to shard001\n  { moveRange : 'test.foo' , min : { num : 0 } , max: { num : 10 }  , to : 'shard001' }\n",
        "netstat" => "Shows status/reachability of servers in the cluster",
        "recreateRangeDeletionTasks" => "Command to recreate range deletion tasks for all unowned ranges on all shards knowing the collection.",
        "repairShardedCollectionChunksHistory" => "Administrative command to repair the effects of SERVER-62065. If the collection has been upgraded through a cluster comprised of binaries which do not contain this command, the chunks cache collections on the shards will miss history entries. This command will correct that and will mark such collections as correctly repaired, so that a subsequent invocation will not cause any changes to the routing information. In rare cases where the history entries are missing due to corrupted restore, the 'force:true' parameter can be passed which will force all history entries to be re-added.",
        "resetPlacementHistory" => "Invoke adminCommand({resetPlacementHistory: 1}) to reset the log of namespace placement changes. Meant to be used only under the guidance of tech support.",
        "untrackUnshardedCollection" => "Internal command, which is exposed for emergency use only. Safely unregisters from the sharding catalog a tracked unsharded collection. Requires the collection to be placed on its primary shard to succeed.",
        "planCacheClear" => "Drops one or all plan cache entries for a collection.",
        "planCacheSetFilter" => "Sets index filter for a query shape. Overrides existing index filter.",
        "refineCollectionShardKey" => "Adds a suffix to the shard key of an existing collection ('refines the shard key').",
        "removeShard" => "remove a shard from the system.",
        "removeShardFromZone" => "removes a shard from the zone",
        "replSetGetStatus" => "Not supported through mongos",
        "reshardCollection" => "Reshard an already sharded collection on a new shard key.",
        "setClusterParameter" => "Set a cluster wide parameter on every node",
        "setDefaultRWConcern" => "Sets the default read or write concern for a cluster",
        "setIndexCommitQuorum" => "Resets the commitQuorum for the given index builds in a collection. Usage:\n{\n    setIndexCommitQuorum: <string> collection name,\n    indexNames: array<string> list of index names,\n    commitQuorum: <string|number|object> option to define the required quorum for\n                  the index builds to commit\n}",
        "shardCollection" => "Shard a collection. Requires key. Optional unique.",
        "shutdown" => "Shuts down the mongos. Must be run against the admin database and either (1) run from localhost or (2) run while authenticated with the shutdown privilege. Spends 'timeoutSecs' in quiesce mode, where the mongos continues to allow operations to run, but directs clients to route new operations to other mongos nodes.",
        "split" => " example: - split the shard that contains give key\n   { split : 'alleyinsider.blog.posts' , find : { ts : 1 } }\n example: - split the shard that contains the key with this as the middle\n   { split : 'alleyinsider.blog.posts' , middle : { ts : 1 } }\n NOTE: this does not move the chunks, it just creates a logical separation.",
        "transitionFromDedicatedConfigServer" => "transition from dedicated config server to config shard",
        "transitionToDedicatedConfigServer" => "transition to dedicated config server",
        "unshardCollection" => "Unshard a sharded collection.",
        "updateZoneKeyRange" => "assigns/remove a range of a sharded collection to a zone",
        _ => return None,
    })
}

pub(crate) fn listing() -> Document {
    let mut commands = Document::new();
    for &name in ROUTER_NAMES {
        let mut entry = if let Some(entry) = crate::command_listing::descriptor(name) {
            entry.clone()
        } else {
            let Some((_, secondary, admin)) = [
                ("isdbgrid", true, false),
                ("listShards", true, true),
                ("transitionFromDedicatedConfigServer", false, true),
                ("transitionToDedicatedConfigServer", false, true),
                ("enableSharding", false, true),
                ("getDatabaseVersion", false, true),
                ("getShardVersion", true, true),
                ("movePrimary", false, true),
                ("changePrimary", false, true),
                ("balancerStatus", false, true),
                ("balancerStart", false, true),
                ("balancerStop", false, true),
                ("shardCollection", true, true),
                ("split", true, true),
                ("mergeAllChunksOnShard", false, true),
                ("clearJumboFlag", true, true),
                ("refineCollectionShardKey", false, true),
                ("addShardToZone", true, true),
                ("removeShardFromZone", true, true),
                ("updateZoneKeyRange", true, true),
                ("balancerCollectionStatus", false, true),
                ("configureCollectionBalancing", false, true),
                ("setAllowMigrations", false, true),
                ("moveChunk", true, true),
                ("moveRange", false, true),
                ("moveCollection", false, true),
                ("removeShard", false, true),
                ("unshardCollection", false, true),
                ("abortUnshardCollection", false, true),
                ("abortMoveCollection", false, true),
                ("abortReshardCollection", false, true),
                ("cleanupReshardCollection", false, true),
                ("commitReshardCollection", false, true),
                ("reshardCollection", false, true),
                ("checkMetadataConsistency", false, false),
                ("recreateRangeDeletionTasks", false, false),
                ("repairShardedCollectionChunksHistory", true, true),
                ("resetPlacementHistory", false, true),
                ("untrackUnshardedCollection", false, true),
                ("addShard", true, true),
                ("netstat", true, true),
            ]
            .into_iter()
            .find(|(k, _, _)| *k == name) else {
                continue;
            };
            doc! {"help": "", "requiresAuth": true,"secondaryOk":secondary,"adminOnly":admin,"apiVersions":[],"deprecatedApiVersions":[]}
        };
        if let Some(msg) = help(name) {
            entry.insert("help", msg);
        }
        if matches!(name, "getParameter" | "setParameter") {
            entry.insert("help", crate::parameters::parameter_help(name, true));
        }
        if matches!(
            name,
            "abortTransaction"
                | "aggregate"
                | "commitTransaction"
                | "count"
                | "distinct"
                | "drop"
                | "dropDatabase"
                | "findAndModify"
                | "getQueryableEncryptionCountInfo"
                | "listCollections"
                | "listDatabases"
                | "listIndexes"
                | "mapReduce"
                | "splitVector"
        ) {
            entry.insert("secondaryOk", true);
        }
        if matches!(
            name,
            "analyzeShardKey" | "getDatabaseVersion" | "getDefaultRWConcern"
        ) {
            entry.insert("secondaryOk", false);
        }
        if matches!(name, "invalidateUserCache") {
            entry.insert("adminOnly", true);
        }
        if matches!(name, "coordinateCommitTransaction") {
            entry.insert("adminOnly", false);
        }
        if matches!(
            name,
            "aggregate"
                | "count"
                | "distinct"
                | "listCollections"
                | "listDatabases"
                | "listIndexes"
                | "mapReduce"
        ) {
            entry.remove("secondaryOverrideOk");
        }
        commands.insert(name, entry);
    }
    doc! {"commands":commands,"ok":1.0}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_lock_diagnostic_belongs_to_members() {
        assert!(!recognized("lockInfo"));
        let catalog = listing();
        let commands = catalog.get_document("commands").unwrap();
        assert!(!commands.contains_key("lockInfo"));
        assert!(commands.contains_key("fsync"));
        assert!(recognized("fsync"));
        assert!(recognized("fsyncUnlock"));
    }
}
