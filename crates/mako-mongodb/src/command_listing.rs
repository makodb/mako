//! Metadata for commands with handlers in this endpoint.
//! Descriptors follow the pinned MongoDB 8.0.38 listCommands captures.
use bson::{doc, Document};
use std::sync::OnceLock;

pub(crate) fn names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        response(false)
            .get_document("commands")
            .unwrap()
            .keys()
            .map(|name| name.as_str().expect("canonical command").to_owned())
            .collect()
    })
}

fn catalog() -> &'static Document {
    static CATALOG: OnceLock<Document> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = Document::new();
        catalog.insert("dbCheck", doc! {"help":crate::storage::database_check::HELP,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("splitVector", doc! {"help": "Internal command.\nexamples:\n  { splitVector : \"blog.post\" , keyPattern:{x:1} , min:{x:10} , max:{x:20}, maxChunkSize:200 }\n  maxChunkSize unit in MBs\n  May optionally specify 'maxSplitPoints' and 'maxChunkObjects' to avoid traversing the whole chunk\n  \n  { splitVector : \"blog.post\" , keyPattern:{x:1} , min:{x:10} , max:{x:20}, force: true }\n  'force' will produce one split point even if data is small; defaults to false\nNOTE: This command may take a while to run", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("autoSplitVector", doc! {"help": "Internal command returning the split points for a chunk, given the maximum chunk size.", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("checkShardingIndex", doc! {"help": "Internal command.\n", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("abortTransaction", doc! {"help": "Aborts a transaction", "requiresAuth": true, "secondaryOk": false, "adminOnly": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("aggregate", doc! {"help": "Runs the aggregation command. See http://dochub.mongodb.org/core/aggregation for more details.", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("buildInfo", doc! {"help": "get version #, etc.\n{ buildinfo:1 }", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("bulkWrite", doc! {"help": "command to apply inserts, updates and deletes in bulk", "requiresAuth": true, "secondaryOk": false, "adminOnly": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("collStats", doc! {"help": "{ collStats:\"blog.posts\" , scale : 1 } scale divides sizes e.g. for KB use 1024.\navgObjSize - in bytes", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("commitTransaction", doc! {"help": "Commits a transaction", "requiresAuth": true, "secondaryOk": false, "adminOnly": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("configureQueryAnalyzer", doc! {"help":crate::query_controls::help("configureQueryAnalyzer"),"requiresAuth":true,"secondaryOk":false,"adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("connectionStatus", doc! {"help": "no help defined", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("count", doc! {"help": "count objects in collection", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("create", doc! {"help": "explicitly creates a collection or view\n{\n  create: <string: collection or view name> [,\n  capped: <bool: capped collection>,\n  autoIndexId: <bool: automatic creation of _id index>,\n  idIndex: <document: _id index specification>,\n  size: <int: size in bytes of the capped collection>,\n  max: <int: max number of documents in the capped collection>,\n  storageEngine: <document: storage engine configuration>,\n  validator: <document: validation rules>,\n  validationLevel: <string: validation level>,\n  validationAction: <string: validation action>,\n  indexOptionDefaults: <document: default configuration for indexes>,\n  viewOn: <string: name of source collection or view>,\n  pipeline: <array<object>: aggregation pipeline stage>,\n  collation: <document: default collation for the collection or view>,\n  changeStreamPreAndPostImages: <document: pre- and post-images options for change streams>,\n  writeConcern: <document: write concern expression for the operation>]\n}", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("createIndexes", doc! {"help": "no help defined", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("currentOp", doc! {"help": "no help defined", "requiresAuth": true, "secondaryOk": true, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("dataSize", doc! {"help": "Determine data size for a set of data in a certain range.\nExample: { dataSize:\"blog.posts\", keyPattern:{x:1}, min:{x:10}, max:{x:55} }\n{min} and {max} parameters are optional. They must either both be included or both omitted.\n{keyPattern} is an optional parameter indicating an index pattern that would be useful for iterating over the min/max bounds.\nIf keyPattern is omitted, it is inferred from the structure of min.\nNote: This command may take a while to run.", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("dbHash", doc! {"help": "no help defined", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("dbStats", doc! {"help": "Get stats on a database. Not instantaneous.\nSlower for databases with large .ns files.\nExample: { dbStats:1, scale:1 }", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("delete", doc! {"help": "delete documents", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("distinct", doc! {"help": "{ distinct : 'collection name' , key : 'a.b' , query : {} }", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("drop", doc! {"help": "drop a collection\n{drop : <collectionName>}", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("dropDatabase", doc! {"help": "drop (delete) this database", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("dropIndexes", doc! {"help": "drop indexes for a collection", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("endSessions", doc! {"help": "end a set of logical sessions", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("explain", doc! {"help": "explain database reads and writes", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("filemd5", doc! {"help": crate::filemd5::HELP, "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("find", doc! {"help": "query for documents", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("findAndModify", doc! {"help": "{ findAndModify: \"collection\", query: {processed:false}, update: {$set: {processed:true}}, new: true}\n{ findAndModify: \"collection\", query: {processed:false}, remove: true, sort: {priority:-1}}\nEither update or remove is required, all other fields have default values.\nOutput is in the \"value\" field\n", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("getCmdLineOpts", doc! {"help": "no help defined", "requiresAuth": true, "secondaryOk": true, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("getMore", doc! {"help": "retrieve more results from an existing cursor", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("getParameter", doc! {"help": crate::parameters::parameter_help("getParameter", false), "requiresAuth": true, "secondaryOk": true, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("hello", doc! {"help": "Check if this server is primary for a replica set\n{ hello : 1 }", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("insert", doc! {"help": "insert documents", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("isMaster", doc! {"help": "Check if this server is primary for a replica set\n{ isMaster : 1 }", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("killAllSessions", doc! {"help": "kill all logical sessions, for a user, and their operations", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("killAllSessionsByPattern", doc! {"help": "kill logical sessions by pattern", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("killCursors", doc! {"help": "Kill a list of cursor ids", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("killOp", doc! {"help": "no help defined", "requiresAuth": true, "secondaryOk": true, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("killSessions", doc! {"help": "kill a logical session and its operations", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("listCollections", doc! {"help": "list collections for this db", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("listCommands", doc! {"help": "get a list of all db commands", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("listDatabases", doc! {"help": "{ listDatabases:1, [filter: <filterObject>] [, nameOnly: true ] }\nlist databases on this server", "requiresAuth": true, "secondaryOk": false, "adminOnly": true, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("listIndexes", doc! {"help": "list indexes for a collection", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("ping", doc! {"help": "a way to check that the server is alive. responds immediately even if server is in a db lock.", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("planCacheClear", doc! {"help": "Drops one or all plan cache entries in a collection.", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": [], "deprecatedApiVersions": []});
        for name in ["planCacheClearFilters", "planCacheListFilters", "planCacheSetFilter"] {
            catalog.insert(name, doc! {"help": crate::plan_cache::filters::help(name), "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "secondaryOverrideOk": true, "apiVersions": [], "deprecatedApiVersions": []});
        }
        catalog.insert("refreshSessions", doc! {"help": "renew a set of logical sessions", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("removeQuerySettings", doc! {"help":crate::query_controls::help("removeQuerySettings"),"requiresAuth":true,"secondaryOk":false,"adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("renameCollection", doc! {"help": " example: { renameCollection: foo.a, to: bar.b }", "requiresAuth": true, "secondaryOk": false, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("setParameter", doc! {"help": crate::parameters::parameter_help("setParameter", false), "requiresAuth": true, "secondaryOk": true, "adminOnly": true, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("setQuerySettings", doc! {"help":crate::query_controls::help("setQuerySettings"),"requiresAuth":true,"secondaryOk":false,"adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("startSession", doc! {"help": "start a logical session", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("update", doc! {"help": "update documents", "requiresAuth": true, "secondaryOk": false, "adminOnly": false, "apiVersions": ["1"], "deprecatedApiVersions": []});
        catalog.insert("validate", doc! {"help": crate::validate::HELP, "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("validateDBMetadata", doc! {"help": crate::storage::validate_metadata::HELP, "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("whatsmyuri", doc! {"help": "{whatsmyuri:1}", "requiresAuth": true, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
        catalog.insert("setIndexCommitQuorum", doc! {"help":crate::commit_quorum::HELP,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("reIndex", doc! {"help":crate::storage::reindex::HELP,"requiresAuth":true,"secondaryOk":true,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("autoCompact", doc! {"help":crate::storage::compaction::AUTO_HELP,"requiresAuth":true,"secondaryOk":true,"adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("compact", doc! {"help":crate::storage::compaction::COMPACT_HELP,"requiresAuth":true,"secondaryOk":true,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        for (name,help) in crate::storage::backup::COMMANDS {
            catalog.insert(name,doc!{"help":help,"requiresAuth":true,"secondaryOk":true,"adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        }
        for &(name,help) in crate::cluster_parameters::COMMANDS {
            catalog.insert(name,doc!{"help":help,"requiresAuth":true,"secondaryOk":name=="getClusterParameter","adminOnly":true,"apiVersions":[],"deprecatedApiVersions":[]});
        }
        catalog.insert("collMod",doc! {"help":crate::index_modify::HELP,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":["1"],"deprecatedApiVersions":[]});
        for &(name,help,admin) in crate::feature_commands::COMMANDS {
            catalog.insert(name,doc!{"help":help,"requiresAuth":true,"secondaryOk":false,"adminOnly":admin,"apiVersions":[],"deprecatedApiVersions":[]});
        }
        for &(name,help) in crate::storage::capped_conversion::COMMANDS {
            catalog.insert(name,doc!{"help":help,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        }
        for name in crate::authorization::COMMANDS.iter().chain(crate::authorization::AUTH_COMMANDS){
            catalog.insert(*name,crate::authorization::descriptor(name));
        }
        for &(name,help) in crate::search_index::COMMANDS {
            catalog.insert(name,doc!{"help":help,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        }
        for entry in crate::server_admin::COMMANDS {
            catalog.insert(entry.name, entry.descriptor());
        }
        catalog.insert("applyOps",doc!{"help":crate::document::apply_ops::HELP,"requiresAuth":true,"secondaryOk":false,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        catalog.insert("mapReduce",doc!{"help":crate::document::map_reduce::HELP,"requiresAuth":true,"secondaryOk":true,"adminOnly":false,"apiVersions":[],"deprecatedApiVersions":[]});
        for entry in crate::deployment_command::COMMANDS {
            catalog.insert(entry.name, entry.descriptor());
        }
        let mut entries: Vec<_> = catalog.into_iter().collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        entries.into_iter().collect()
    })
}

pub(crate) fn descriptor(name: &str) -> Option<&'static Document> {
    if name == "mapReduce" && crate::replica::active() && !crate::router::active() {
        return Some(member_map_reduce());
    }
    catalog().get_document(name).ok()
}

fn member_map_reduce() -> &'static Document {
    static COMMAND: OnceLock<Document> = OnceLock::new();
    COMMAND.get_or_init(|| {
        doc! {
            "help":crate::document::map_reduce::HELP,"requiresAuth":true,
            "secondaryOk":false,"adminOnly":false,"secondaryOverrideOk":true,
            "apiVersions":[],"deprecatedApiVersions":[]
        }
    })
}

pub(crate) fn response(include_test_commands: bool) -> Document {
    let mut commands = catalog().clone();
    if crate::replica::active() {
        commands.insert("mapReduce", member_map_reduce().clone());
    }
    if include_test_commands {
        commands.insert(
            "configureFailPoint",
            crate::deployment_command::test_commands::listing(),
        );
        commands.insert(
            "testVersion2",
            doc! {"help":"no help defined","requiresAuth":true,"secondaryOk":true,
            "adminOnly":false,"apiVersions":["2"],"deprecatedApiVersions":[]},
        );
        commands.insert("refreshLogicalSessionCacheNow", doc! {"help": "force the logical session cache to refresh. Test command only.", "requiresAuth": false, "secondaryOk": true, "adminOnly": false, "apiVersions": [], "deprecatedApiVersions": []});
    }
    doc! {"commands":commands,"ok":1.0}
}
