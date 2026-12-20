"""Verify placement on mongos and at the same config member's direct endpoint."""
from bson import BSON, Timestamp

from router_replacement import fast_placement

ZERO = Timestamp(0, 0)


def check_registration(router, direct, checks):
    # Registration must follow request parsing. A failure after dispatch
    # can leave a real primary and database version behind.
    commands = [
        ({"create": "items", "unknown": True}, 40415, False),
        ({"create": "items", "capped": True}, 72, False),
        ({"create": "items", "validator": 3}, 14, False),
        ({"create": "items", "viewOn": "v", "pipeline": 1}, 14, False),
        ({"create": "items", "clusteredIndex": {}}, 40414, False),
        ({"create": "items", "clusteredIndex": True, "size": 30}, 6049200, False),
        ({"create": "items", "clusteredIndex": {"key": {"k": 1}, "unique": True}}, 197, True),
        ({"create": "items", "clusteredIndex": True}, 5979703, True),
        ({"create": "items", "validator": {"$bad": 2}}, 2, True),
        ({"createIndexes": "items", "indexes": "x"}, 14, False),
        ({"createIndexes": "items", "indexes": []}, 2, True),
        ({"createIndexes": "items", "indexes": [{}]}, 9, True),
        ({"listIndexes": "items", "unknown": 1}, 40415, False),
        ({"listIndexes": "items", "cursor": 0}, 14, False),
        ({"listIndexes": "items"}, 26, True),
        ({"collStats": 1}, 73, False),
        ({"collStats": "items", "scale": -1}, 4390200, True),
        ({"collStats": "items", "scale": True}, 4390201, True),
        ({"collStats": "items", "maxTimeMS": -1}, 2, False),
        ({"insert": "items", "documents": []}, 16, False),
        ({"insert": "items", "documents": [{"_id": 0}], "unknown": 1}, 40415, False),
        ({"update": "items", "updates": [{}]}, 40414, False),
    ]
    for i, (query, code, registered) in enumerate(commands):
        db = "version_ddl_" + str(i)
        reply = router[db].command(query, check=False)
        found = bool(router.config.databases.find_one({"_id": db}))
        assert reply.get("code") == code and found == registered, (db, reply, found)
        checks.append(("registration", i, code, found))
        if found:
            router.drop_database(db)
    names = ["version_batch_" + str(i) for i in range(3)]
    result = router.admin.command({
        "bulkWrite": 1, "ops": [{"delete": 0, "filter": {"_id": 1}},
                                 {"update": 1, "filter": {"_id": 1}, "updateMods": {"$set": {"x": 1}}}],
        "nsInfo": [{"ns": name + ".items"} for name in names], "cursor": {},
    })
    assert result["nErrors"] == 0
    for name in names:
        assert router.config.databases.find_one({"_id": name})
        assert not direct[name].items.count_documents({})
        checks.append(("bulk", name))
        router.drop_database(name)


def check_untargeted(router, direct, db, checks):
    ns = db + ".items"
    direct[db].items.create_index("local")
    direct[db].destination.insert_one({"_id": 72})
    for cmd, expected in [
        ({"renameCollection": ns, "to": db + ".other"}, 26),
        ({"renameCollection": ns, "to": "version_missing.other"}, 26),
        ({"convertToCapped": "items", "size": 65536}, 26),
        ({"collMod": "items", "validator": {"k": 99}}, 26),
        ({"dropIndexes": "items", "index": "*"}, 26),
        ({"validate": "items"}, 26),
        ({"compact": "items"}, 115),
        ({"planCacheClear": "items"}, 26),
        ({"filemd5": 1, "root": "test"}, 26),
        ({"explain": {"count": "items"}}, 26),
        ({"explain": {"distinct": "items", "key": "_id"}}, 26),
        ({"aggregate": "items", "pipeline": [{"$collStats": {"count": {}}}], "cursor": {}}, 26),
        ({"aggregate": "items", "pipeline": [{"$invalid": 1}], "cursor": {}}, 40324),
    ]:
        database = router.admin if "renameCollection" in cmd else router[db]
        result = database.command(cmd, check=False)
        assert result.get("code") == expected, (cmd, result)
        checks.append(("untargeted", next(iter(cmd)), result["code"], result["errmsg"]))
    for stage in [{"$indexStats": {}}, {"$planCacheStats": {}}, {"$facet": {"all": []}},
                  {"$out": "destination"}, {"$merge": "destination"},
                  {"$out": {"db": "version_missing", "coll": "copy"}}]:
        for cursor in [{}, {"batchSize": 0}]:
            result = router[db].command({"aggregate": "items", "pipeline": [stage], "cursor": cursor})
            assert result["cursor"] == {"ns": ns, "firstBatch": [], "id": 0}, (stage, result)
            checks.append(("untargeted pipeline", stage, cursor))
    result = router[db].command({"count": "items", "query": {"k": {"$bad": 1}}})
    assert result["shards"] == {} and result["n"] == 0
    assert direct[db].items.find_one() == {"_id": 10}
    assert direct[db].destination.find_one() == {"_id": 72}
    assert {i["name"] for i in direct[db].items.list_indexes()} == {"_id_", "local_1"}
    assert not next(direct[db].list_collections(filter={"name": "items"}))["options"]
    assert not router.config.databases.find_one({"_id": {"$in": [db, "version_missing"]}})
    assert not direct.version_missing.list_collection_names()


def run(router, direct, address):
    checks = []
    admin = router.admin
    shard = direct.admin

    def version(ns, full=False):
        reply = shard.command({"getShardVersion": ns, "fullMetadata": full})
        assert reply["configServer"] == address, reply
        assert ("metadata" in reply) == bool(full), reply
        return reply

    def untracked(ns, expected):
        result = version(ns, True)
        assert result["global"] == expected and result["metadata"] == {}, result
        state = shard.command("shardingState")["versions"].get(ns)
        want = {"placementVersion": ZERO, "timestamp": ZERO} if expected == ZERO else None
        assert state == want, (ns, state, want)
        checks.append(("untracked", ns, expected))

    def placement(db):
        row = router.config.databases.find_one({"_id": db})
        member = shard.command({"getDatabaseVersion": db})
        if row:
            assert row["version"] == member["dbVersion"] and member["isPrimaryShardForDb"], member
            for command, key in [("getDatabaseVersion", "dbVersion"), ("getShardVersion", "version")]:
                result = admin.command({command: db})
                assert result[key] == member["dbVersion"] and result["primaryShard"] == row["primary"], result
        else:
            assert member["dbVersion"] == {} and "isPrimaryShardForDb" not in member, member
            assert admin.command({"getDatabaseVersion": db}, check=False)["code"] == 26
        checks.append(("database", db, bool(row)))
        return member["dbVersion"]

    def tracked(ns, unsharded=False):
        row = router.config.collections.find_one({"_id": ns})
        chunks = list(router.config.chunks.find({"uuid": row["uuid"]}).sort("min"))
        highest = max(c["lastmod"] for c in chunks)
        admin.command({"flushRouterConfig": ns})
        for flag in [True, 1, 2, "yes", False, None, 0]:
            routed = admin.command({"getShardVersion": ns, "fullMetadata": flag})
            member = version(ns, flag)
            assert highest == routed["version"] == member["global"]
            assert row["lastmodEpoch"] == routed["versionEpoch"]
            assert row["timestamp"] == routed["versionTimestamp"]
            assert ("chunks" in routed) == bool(flag)
            if flag:
                assert routed["chunks"] == [[c["min"], c["max"]] for c in chunks]
                info = member["metadata"]
                if unsharded:
                    assert info == {}, info
                else:
                    for label in ("collVersion", "shardVersion"):
                        assert info[label] == highest
                        assert info[label + "Epoch"] == row["lastmodEpoch"]
                        assert info[label + "Timestamp"] == row["timestamp"]
                    assert info["keyPattern"] == row["key"] and info["chunks"] == routed["chunks"]
            checks.append(("tracked", ns, unsharded, str(flag), routed.get("chunks")))
        state = shard.command("shardingState")["versions"][ns]
        assert state == {"placementVersion": highest, "timestamp": row["timestamp"]}, state

    for endpoint in (router, direct):
        for name, target in [("getShardVersion", "version_empty.rows"), ("getDatabaseVersion", "version_empty")]:
            for value in [None, True, 1, {}, [], "", "bad db", "a.b.c", "a..b", "a"*64, ".x", "a.b\0c"]:
                for opt in [{}, {"help": True}]:
                    result = endpoint.admin.command({name: value, **opt}, check=False)
                    fields = {k: v for k, v in result.items() if k in ("ok", "errmsg", "code", "codeName", "help")}
                    checks.append((name, str(value), bool(opt), BSON.encode(fields)))
            for opt in [{"unknown": 1}, {"fullMetadata": True}, {"maxTimeMS": -1}, {"writeConcern": {"w": 1}},
                        {"apiVersion": "1", "apiStrict": True}, {"readConcern": {"level": "majority"}}]:
                result = endpoint.admin.command({name: target, **opt}, check=False)
                checks.append((name, opt, result.get("code")))

    check_registration(router, direct, checks)
    db = "version_probe"
    ns = db + ".items"
    assert not placement(db)
    untracked(ns, "UNKNOWN")
    assert not list(router[db].items.find({}))
    direct[db].items.insert_one({"_id": 10})
    assert not placement(db)
    untracked(ns, ZERO)
    check_untargeted(router, direct, db, checks)
    for query in [{"find": "items"}, {"count": "items"}, {"distinct": "items", "key": "_id"},
                  {"aggregate": "items", "pipeline": [], "cursor": {}}, {"listCollections": 1, "nameOnly": True}]:
        reply = router[db].command(query)
        assert reply.get("cursor", {}).get("firstBatch", []) == []
        assert reply.get("values", []) == [] and reply.get("n", 0) == 0
        checks.append(("unregistered", next(iter(query))))
    for query in [{"drop": "items"}, {"dropDatabase": 1}]:
        router[db].command(query)
        assert direct[db].items.find_one({"_id": 10}) == {"_id": 10}
        assert not placement(db)
    assert router[db].items.update_one({"_id": 10}, {"$set": {"k": 10}}).matched_count == 1
    first = placement(db)
    assert first
    router[db].items.insert_many([{"_id": i, "k": i} for i in range(10)])
    router[db].items.create_index("k")
    router[db].command({"create": "view", "viewOn": "items", "pipeline": []})
    untracked(db + ".view", ZERO)
    untracked(db + ".empty", "UNKNOWN")
    assert not list(router[db].empty.find({}))
    untracked(db + ".empty", ZERO)
    admin.command({"shardCollection": ns, "key": {"k": 1}})
    tracked(ns)
    admin.command({"split": ns, "middle": {"k": 5}})
    tracked(ns)
    with fast_placement(direct):
        admin.command({"unshardCollection": ns, "toShard": "config"})
    tracked(ns, unsharded=True)
    router[db].items.drop()
    untracked(ns, "UNKNOWN")
    assert placement(db) == first
    router.drop_database(db)
    assert not placement(db)
    untracked(db + ".empty", ZERO)
    admin.command({"enableSharding": db})
    assert placement(db) != first
    router.drop_database(db)

    # A direct drop removes the physical namespace. Only the subsequent
    # routed operation retires its placement records.
    for index, query in enumerate([{"drop": "items"}, {"dropDatabase": 1}]):
        db = "version_orphan_" + str(index)
        ns = db + ".items"
        admin.command({"shardCollection": ns, "key": {"_id": 1}})
        router[db].items.insert_one({"_id": 1})
        old = placement(db)
        tracked(ns)
        row = router.config.collections.find_one({"_id": ns})
        direct[db].command(query)
        assert placement(db) == old and direct[db].items.count_documents({}) == 0
        tracked(ns)
        reply = router[db].command({"checkMetadataConsistency": 1})
        issue, = reply["cursor"]["firstBatch"]
        assert issue["type"] == "MissingLocalCollection"
        assert issue["details"] == {"namespace": ns, "uuid": row["uuid"], "shard": "config"}
        router[db].command(query)
        assert not router.config.collections.find_one({"_id": ns})
        assert not router.config.chunks.count_documents({"uuid": row["uuid"]})
        assert bool(placement(db)) == ("drop" in query)
        router.drop_database(db)
    return checks
