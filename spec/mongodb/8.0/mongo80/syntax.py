"""Reviewed request forms from command pages without a standard field table."""

from . import fields
from .terms import Kind, Ref

# These are positive forms for the selected histories. A literal one in
# a template alone does not establish rejection of other values.
GROUPS = {
    "integer one": ("abortTransaction buildInfo commitTransaction connPoolStats getAuditConfig "
                    "getCmdLineOpts hello hostInfo invalidateUserCache isdbgrid listCommands "
                    "logout ping replSetAbortPrimaryCatchUp serverStatus setParameter shardingState "
                    "transitionFromDedicatedConfigServer transitionToDedicatedConfigServer"),
    "string": ("abortReshardCollection cleanupReshardCollection collMod commitReshardCollection "
               "getLog logApplicationMessage movePrimary setFeatureCompatibilityVersion"),
    "document array": "endSessions killAllSessions killAllSessionsByPattern killSessions refreshSessions",
    "document": "replSetInitiate setClusterParameter",
    "string or integer one": "flushRouterConfig",
    # The manual's ObjectId and the integer file IDs from the release's core/filemd5 test.
    "object id or integer": "filemd5",
    "integer": "replSetFreeze",
    "boolean": "replSetMaintenance",
}
ARGUMENTS = {name: label for label, group in GROUPS.items() for name in group.split()}
OTHER = {"applyOps": "internal, no entry grammar", "authenticate": "authentication helper",
         "whatsmyuri": "no input template"}

# No shell template on these three pages. Keep the alternate source and
# line of every input separate from the primary manual inventory.
ALTERNATE = {
    "applyOps": ("release/src/mongo/db/repl/apply_ops.idl", "replay.empty", (
        (43, "applyOps", "document array", "applyOps:"),)),
    "authenticate": ("drivers/auth/auth.md", "x509.login", (
        (263, "authenticate", "integer one", '"authenticate": 1'),
        (263, "mechanism", "X.509 mechanism", '"mechanism": "MONGODB-X509"'),
        (274, "user", "string", 'user: "C='))),
    "whatsmyuri": ("release/jstests/concurrency/fsm_libs/worker_thread.js", "internal.client", (
        (130, "whatsmyuri", "integer one", "runCommand({whatsmyuri: 1})"),)),
}

# These pages have tables for other fields. Pin the actual first command
# element separately, including two that only show shell helper syntax.
FIRST = {
    "autoCompact": (43, "boolean", "<boolean>"),
    "balancerCollectionStatus": (53, "namespace", '"<db>.<collection>"'),
    "balancerStatus": (49, "integer one", "1"),
    "bulkWrite": (47, "integer one", "1"),
    "connectionStatus": (44, "integer one", "1"),
    "currentOp": (53, "integer one", "1"),
    "dropConnections": (42, "integer one", "1"),
    "dropDatabase": (45, "integer one", "1"),
    "fsyncUnlock": (59, "integer one", "1"),
    "killOp": (53, "integer one", "1"),
    "listCollections": (52, "integer one", "1"),
    "listDatabases": (43, "integer one", "1"),
    "listShards": (44, "integer one", "1"),
    "lockInfo": (45, "integer one", "1"),
    "moveRange": (51, "namespace", "<namespace>"),
    "planCacheClear": (54, "string", "<collection>"),
    "removeShard": (67, "string", "<shardToRemove>"),
    "replSetGetStatus": (58, "integer one", "1"),
    "replSetReconfig": (48, "document", "<new_config_document>"),
    "rotateCertificates": (51, "integer one", "1"),
    "startSession": (49, "integer one", "1"),
    "top": (62, "integer one", "1"),
    "validateDBMetadata": (50, "integer one", "1"),
}
FIRST_RELEASE = {
    "analyzeShardKey": ("release/src/mongo/s/analyze_shard_key_cmd.idl", 313, "namespace",
                        {309: "command_name: analyzeShardKey", 311: "namespace: type", 313: "type: namespacestring"}),
    "getShardMap": ("release/jstests/libs/discover_topology.js", 34, "integer one",
                    {34: "const shardMap = conn.adminCommand({getShardMap: 1});"}),
}

TRANSACTION = {56: {"txnNumber": "long"}, 57: {"writeConcern": "document"},
               58: {"autocommit": "literal false"}, 59: {"comment": "any"}}

# A source line can declare several paths. Parent selection and field
# labels are human reviewed. The extractor verifies every token.
SUPPLEMENT = {
    "abortTransaction": TRANSACTION,
    "commitTransaction": TRANSACTION,
    "filemd5": {53: {"root": "string"}},
    "hello": {78: {"saslSupportedMechs": "string"}, 79: {"comment": "any"}},
    "movePrimary": {26: {"to": "string"}},
    "endSessions": {51: {"endSessions[].id": "uuid"}},
    "killSessions": {34: {"killSessions[].id": "uuid"}},
    "refreshSessions": {46: {"refreshSessions[].id": "uuid"}},
    "killAllSessions": {33: {"killAllSessions[].user": "string", "killAllSessions[].db": "string"}},
    "killAllSessionsByPattern": {
        62: {"killAllSessionsByPattern[].lsid": "document", "killAllSessionsByPattern[].lsid.id": "uuid"},
        65: {"killAllSessionsByPattern[].uid": "binary"},
        68: {"killAllSessionsByPattern[].users": "document array",
             "killAllSessionsByPattern[].users[].user": "string",
             "killAllSessionsByPattern[].users[].db": "string"},
        73: {"killAllSessionsByPattern[].roles": "document array",
             "killAllSessionsByPattern[].roles[].role": "string",
             "killAllSessionsByPattern[].roles[].db": "string"},
    },
    "replSetInitiate": {
        64: {"replSetInitiate._id": "string"},
        65: {"replSetInitiate.members": "document array"},
        66: {"replSetInitiate.members[]._id": "integer", "replSetInitiate.members[].host": "string"},
    },
    "setParameter": {44: {"<parameter>": "any"}},
    "setClusterParameter": {46: {"setClusterParameter.<parameter>": "any"}},
    "setFeatureCompatibilityVersion": {
        58: {"confirm": "boolean"},
        59: {"writeConcern": "document", "writeConcern.wtimeout": "integer"},
    },
    "serverStatus": {
        97: {"repl": "zero or one", "metrics": "zero or one or document", "locks": "zero or one"},
        105: {"metrics.query": "document", "metrics.query.multiPlanner": "document",
              "metrics.query.multiPlanner.histograms": "boolean"},
        127: {"none": "zero or one"},
    },
    "collMod": {
        83: {"index": "document"},
        84: {"index.keyPattern": "document", "index.name": "string"},
        85: {"index.expireAfterSeconds": "number"},
        86: {"index.hidden": "boolean"},
        87: {"index.prepareUnique": "boolean"},
        88: {"index.unique": "boolean"},
        90: {"dryRun": "boolean"},
        202: {"validator": "document"},
        223: {"validationLevel": "string"},
        233: {"validationAction": "string"},
        256: {"viewOn": "string"},
        265: {"pipeline": "pipeline"},
        317: {"expireAfterSeconds": "number or off"},
        339: {"timeseries": "document", "timeseries.granularity": "string"},
        352: {"timeseries.bucketRoundingSeconds": "number"},
        353: {"timeseries.bucketMaxSpanSeconds": "number"},
        413: {"cappedSize": "number"},
        414: {"cappedMax": "number"},
        436: {"changeStreamPreAndPostImages": "document", "changeStreamPreAndPostImages.enabled": "boolean"},
        464: {"comment": "any"},
        481: {"writeConcern.w": "integer or write concern name"},
    },
}


def values(request, path):
    if path == "setClusterParameter.<parameter>":
        options = request["setClusterParameter"]
        return list(options.values()) if type(options) is dict else []
    if path == "<parameter>":
        # The only top-level dynamic form in this ledger is setParameter.
        metadata = {"setParameter", "comment", "apiVersion", "apiStrict", "apiDeprecationErrors",
                    "lsid", "maxTimeMS", "readConcern", "writeConcern"}
        return [v for k, v in request.items() if k not in metadata and not k.startswith("$")]
    return fields.values(request, path)


def accepts(label, value):
    if label == "X.509 mechanism":
        return value == "MONGODB-X509"
    if label == "long":
        return value.kind is Kind.INT64 if type(value) is Ref else Kind.INT64.accepts(value)
    if label == "string" and type(value) is Ref and value.kind is Kind.STRING:
        return True
    if label == "document array":
        return type(value) is list and all(type(item) is dict for item in value)
    if label == "literal false":
        return value is False
    if label == "zero or one or document":
        return type(value) is dict or fields.compatible("zero or one", value)
    if label == "string or integer one":
        return type(value) is str or fields.compatible("integer one", value)
    if label == "number or off":
        return value == "off" or fields.compatible("number", value)
    if label == "object id or integer":
        return accepts("object id", value) or Kind.INTEGER.accepts(value)
    if label == "integer or write concern name":
        return Kind.INTEGER.accepts(value) or Kind.NONEMPTY.accepts(value)
    if label in ("uuid", "binary", "object id"):
        kind = {"uuid": Kind.UUID, "binary": Kind.BINARY, "object id": Kind.OBJECT_ID}[label]
        return value.kind is kind if type(value) is Ref else kind.accepts(value)
    return fields.compatible(label, value)
