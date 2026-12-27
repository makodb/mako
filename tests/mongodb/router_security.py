"""Authenticated mongos and router checks with isolated users and roles."""
import secrets

from pymongo import MongoClient
from pymongo.errors import OperationFailure

from retry_writes import send


def run(anonymous, address, member_address):
    password = secrets.token_urlsafe(24)
    initial = send(address, {"createUser": "manager", "pwd": password, "roles": ["root"], "$db": "admin"})
    assert initial["ok"] and not initial.get("writeConcernError"), initial.get("code")
    checks = []

    def connect(user):
        return MongoClient(address, username=user, password=password, authSource="admin",
                           authMechanism="SCRAM-SHA-256", maxPoolSize=1, serverSelectionTimeoutMS=20000)

    ns = "shop.secure"
    commands = [
        {"listShards": 1}, {"getShardMap": 1}, {"getDatabaseVersion": "shop"},
        {"getShardVersion": ns}, {"balancerStatus": 1}, {"balancerCollectionStatus": ns},
        {"configureCollectionBalancing": ns, "chunkSize": 2}, {"setAllowMigrations": ns, "allowMigrations": True},
        {"shardCollection": ns, "key": {"x": 1}}, {"split": ns, "middle": {"x": 10}},
        {"mergeChunks": ns, "bounds": [{"x": 5}, {"x": 8}]},
        {"mergeAllChunksOnShard": ns, "shard": "config"}, {"clearJumboFlag": ns, "find": {"x": 1}},
        {"refineCollectionShardKey": ns, "key": {"x": 1}},
        {"moveRange": ns, "toShard": "config", "min": {"x": 1}},
        {"moveChunk": ns, "to": "config", "find": {"x": 1}},
        {"moveCollection": ns, "toShard": "config"}, {"removeShard": "absent"},
        {"addShardToZone": "config", "zone": "west"}, {"removeShardFromZone": "config", "zone": "east"},
        {"updateZoneKeyRange": ns, "min": {"x": 1}, "max": {"x": 2}, "zone": None},
        {"flushRouterConfig": ns}, {"balancerStop": 1}, {"enableSharding": "shop"},
        {"movePrimary": "shop", "to": "config"}, {"changePrimary": "shop", "to": "config"},
        {"unshardCollection": ns, "toShard": "absent"}, {"abortUnshardCollection": ns},
        {"abortMoveCollection": ns}, {"abortReshardCollection": ns}, {"commitReshardCollection": ns},
        {"cleanupReshardCollection": ns}, {"reshardCollection": ns, "key": {"x": 1}},
        {"repairShardedCollectionChunksHistory": ns}, {"resetPlacementHistory": 1},
    ]

    def exercise(user, conn):
        def optional(target, endpoint):
            for db, query in [
                ("shop", {"analyze": "secure"}),
                ("shop", {"dbCheck": "absent"}),
                ("shop", {"dbCheck": "secure", "help": True}),
                ("shop", {"dbCheck": "secure", "unknown": 1}),
                ("shop", {"setProfilingFilterGlobally": 1, "filter": {}}),
                ("admin", {"setProfilingFilterGlobally": 1, "filter": "unset"}),
                ("admin", {"getChangeStreamState": 1}),
                ("admin", {"setChangeStreamState": 1, "enabled": True}),
                ("admin", {"listDatabasesForAllTenants": 1}),
            ]:
                try:
                    code = target[db].command(query, check=False).get("code")
                except OperationFailure as exc:
                    code = exc.code
                if "dbCheck" in query:
                    if endpoint == "router":
                        expected = 59
                    elif query.get("help") and user != "anonymous":
                        expected = None
                    elif user in ("manager", "clusterAdmin", "clusterManager", "anyDbCheck"):
                        expected = 40415 if query.get("unknown") else 26
                    else:
                        expected = 13
                    assert code == expected, (user, endpoint, query, code)
                checks.append((user, endpoint, db, next(iter(query)), code))

        optional(conn, "router")
        for database, query in [
            ("shop", {"recreateRangeDeletionTasks": "secure", "skipEmptyRanges": True}),
            ("admin", {"untrackUnshardedCollection": ns}),
        ]:
            try:
                code = conn[database].command(query, check=False).get("code")
            except OperationFailure as exc:
                code = exc.code
            if user in ("anonymous", "manager"):
                assert code == 13, (user, query, code)
            checks.append((user, next(iter(query)), code))
        vectors = [
            {"splitVector": ns, "keyPattern": {"x": 1}, "force": True},
            {"autoSplitVector": "secure", "keyPattern": {"x": 1}, "min": {}, "max": {}, "maxChunkSizeBytes": 1 << 20},
            {"checkShardingIndex": ns, "keyPattern": {"x": 1}},
        ]
        for query in vectors:
            reply = conn.shop.command(query, check=False)
            checks.append((user, "router", next(iter(query)), reply.get("code")))
        if user in ("manager", "clusterAdmin", "clusterManager", "readWriteAnyDatabase", "ns_splitVector", "ns_find",
                    "ns_getShardVersion", "database", "clusterSplitVector", "clusterInternal", "dbAdminAnyDatabase",
                    "readState", "writeState", "globalProfiler", "shopProfiler", "clusterProfiler", "analyzeRows",
                    "anyDbCheck", "clusterDbCheck", "databaseDbCheck", "allDbCheck", "nsDbCheck"):
            with MongoClient(member_address, username=user, password=password, authSource="admin", directConnection=True,
                             authMechanism="SCRAM-SHA-256", serverSelectionTimeoutMS=20000) as shard:
                optional(shard, "member")
                for query in vectors:
                    reply = shard.shop.command(query, check=False)
                    checks.append((user, "member", next(iter(query)), reply.get("code")))
                for query in [{"getShardVersion": ns}, {"getShardVersion": "shop"}, {"getDatabaseVersion": "shop"}]:
                    reply = shard.admin.command(query, check=False)
                    checks.append((user, "member", query, reply.get("code")))
        for query in [{"features": 1}, {"features": 1, "oidReset": False}, {"features": 1, "oidReset": True},
                      {"connPoolSync": 1}, {"listSearchIndexes": "secure"}]:
            try:
                code = conn.shop.command(query, check=False).get("code")
            except OperationFailure as exc:
                code = exc.code
            if user == "anonymous":
                assert code == 13, (query, code)
            if user == "manager":
                assert code == (31082 if "listSearchIndexes" in query else None), (query, code)
            checks.append((user, query, code))
        for query in commands:
            try:
                reply = conn.admin.command(query, check=False)
                result = (reply["ok"], reply.get("code"))
            except OperationFailure as exc:
                result = (0, exc.code)
            if user == "anonymous":
                assert result == (0, 13), (query, result)
            if user == "manager":
                assert result[1] != 13, (query, result)
            checks.append((user, next(iter(query)), result))
        for database, target in [("admin", 1), ("shop", 1), ("shop", "secure"), ("shop", "other"),
                                 ("shop", "system.views"), ("shop", "$cmd.aggregate"), ("config", 1)]:
            try:
                reply = conn[database].command({"checkMetadataConsistency": target}, check=False)
                code = reply.get("code")
            except OperationFailure as exc:
                code = exc.code
            assert code is None or code == 13
            checks.append((user, "checkMetadataConsistency", database, target, code))

    with connect("manager") as root:
        admin = root.admin
        if not admin.command("listShards")["shards"]:
            admin.command("transitionFromDedicatedConfigServer")
        member, = admin.command("listShards")["shards"]
        commands.extend([{"addShard": member["host"]}, {"addshard": member["host"], "name": "config"},
                         {"netstat": 1}])
        admin.command("balancerStop")
        admin.command({"shardCollection": ns, "key": {"x": 1}})
        exercise("anonymous", anonymous)
        exercise("manager", root)

        def check_role(name):
            admin.command({"createUser": name, "pwd": password, "roles": [name]})
            with connect(name) as visitor:
                exercise(name, visitor)

        for role in ("clusterManager", "clusterMonitor", "clusterAdmin", "readWriteAnyDatabase", "backup", "restore",
                     "dbAdminAnyDatabase"):
            check_role(role)

        def custom(name, *grants):
            privileges = []
            for target, actions in grants:
                if target == "cluster":
                    resource = {"cluster": True}
                elif target == "any":
                    resource = {"anyResource": True}
                else:
                    db, coll = target.split(".", 1)
                    resource = {"db": db, "collection": coll}
                privileges.append({"resource": resource, "actions": actions.split()})
            admin.command({"createRole": name, "roles": [], "privileges": privileges})
            check_role(name)

        for action in ("enableSharding", "moveChunk", "moveCollection", "splitChunk", "splitVector", "find",
                       "clearJumboFlag", "refineCollectionShardKey", "getShardVersion", "unshardCollection", "reshardCollection"):
            custom("ns_" + action, (ns, action))
        custom("registerShard", ("cluster", "addShard"))
        custom("monitorNet", ("cluster", "netstat"))
        custom("resetIdentifiers", ("cluster", "oidReset"))
        custom("syncPool", ("cluster", "connPoolSync"))
        custom("listSearch", (ns, "listSearchIndexes"))
        custom("checkCluster", ("cluster", "checkMetadataConsistency"))
        custom("checkDatabase", ("shop.", "checkMetadataConsistency"))
        custom("checkNamespace", (ns, "checkMetadataConsistency"))
        custom("otherCollection", ("shop.other", "moveChunk splitChunk enableSharding"))
        custom("database", ("shop.", "enableSharding moveChunk getDatabaseVersion"))
        custom("clusterEnable", ("cluster", "enableSharding"))
        custom("namespaceInternal", (ns, "internal"))
        custom("clusterInternal", ("cluster", "internal"))
        custom("clusterSplitVector", ("cluster", "splitVector"))
        custom("readState", ("cluster", "getChangeStreamState"))
        custom("writeState", ("cluster", "setChangeStreamState"))
        custom("globalProfiler", (".", "enableProfiler"))
        custom("shopProfiler", ("shop.", "enableProfiler"))
        custom("clusterProfiler", ("cluster", "enableProfiler"))
        custom("analyzeRows", (ns, "analyze"))
        for name, target in [("any", "any"), ("cluster", "cluster"), ("database", "shop."),
                             ("all", "."), ("ns", ns)]:
            custom(name + "DbCheck", (target, "dbCheck"))
        custom("placementHistory", ("admin.", "moveChunk"))
        custom("clusterRead", ("cluster", "listShards getShardMap"))
        custom("collectionRows", ("config.collections", "find update"))
        custom("shardRows", ("config.shards", "update"))
        custom("memberships", ("config.shards", "update"), ("config.tags", "find"))
        custom("tagRows", ("config.tags", "find update remove"))
        custom("ranges", ("config.shards", "find"), ("config.tags", "find update remove"))
        custom("settings", ("config.settings", "find update"))
        assert root.shop.secure.count_documents({}) == 0
    return checks
