"""Sharded collection lifecycle and driver writes on one config shard."""
from datetime import datetime

from bson import Binary, MaxKey, MinKey, ObjectId, Timestamp

from retry_writes import send


def capture(address, checks):
    """Keep command status, write errors and stable parts of the shard response."""
    def command(query, database="admin"):
        reply = send(address, {**query, "$db": database})
        result = {k: reply[k] for k in (
            "ok", "code", "codeName", "collectionsharded", "n", "nModified",
            "shards", "info", "value", "numIndexesAfter", "nIndexesWas",
        ) if k in reply}
        if "writeErrors" in reply:
            result["writeErrors"] = [(e["index"], e["code"]) for e in reply["writeErrors"]]
        if "writeConcernError" in reply:
            result["writeConcernError"] = reply["writeConcernError"]["code"]
        if "raw" in reply:
            raw, = reply["raw"].values()
            result["raw"] = {k: raw[k] for k in (
                "ok", "code", "codeName", "nIndexesWas", "numIndexesBefore",
                "numIndexesAfter", "note", "msg", "commitQuorum", "createdCollectionAutomatically",
            ) if k in raw}
        checks.append((next(iter(query)), result))
        return reply

    return command


def options(command):
    for i, key in enumerate([
        {}, {"x": -1}, {"x": True}, {"x": 1.0}, {"x": 0}, {"x": "asc"},
        {"x": "hashed", "y": "hashed"}, {"x": 1, "y": "hashed", "z": 1},
        {"$x": 1}, {"x.$i": 1}, {"x.": 1}, {"": 1}, {"x..y": 1}, {"x.0": 1},
        {"x": 1, "x.y": 1}, {"_id": "hashed"}, {"_id.sub": 1}, [], True, None,
    ]):
        command({"shardCollection": f"shop.key{i}", "key": key})
    for ns in ["db", "db.", ".name", "shop.$x", "shop.system.test", "local.data",
               "admin.test", "config.test", "shop.parts.stock", "", 1, {}, None]:
        command({"shardCollection": ns, "key": {"x": 1}})
    for i, opts in enumerate([
        {"unique": 1}, {"unexpected": 1}, {"collation": {"locale": "en"}},
        {"collation": {"locale": "simple"}}, {"numInitialChunks": -1},
        {"numInitialChunks": "abc"}, {"presplitHashedZones": True},
        {"implicitlyCreateIndex": False}, {"enforceUniquenessCheck": 1},
        {"key": {"x": "hashed"}, "unique": True}, {"key": {"_id": 1}, "unique": True},
        {"key": {"x": "hashed"}, "numInitialChunks": 4}, {"timeseries": {}},
    ]):
        command({"shardCollection": f"shop.opt{i}", "key": {"x": 1}, **opts})


def indexes(db, command, checks):
    for name, options, values, index, extra in [
        ("populated", {}, {"x": 5}, None, {}),
        ("implicit", {}, None, None, {"implicitlyCreateIndex": False}),
        ("prefix", {}, {"x": 5}, {"key": {"x": 1, "y": 1}}, {}),
        ("missing", {}, {"y": 5}, {"key": {"x": 1}}, {}),
        ("array", {}, {"x": [1]}, {"key": {"x": 1}}, {}),
        ("tail", {}, {"x": 1, "y": [1]}, {"key": {"x": 1, "y": 1}}, {}),
        ("incompatible", {}, None, {"key": {"y": 1}, "unique": True}, {}),
        ("notunique", {}, {"x": 1}, {"key": {"x": 1}}, {"unique": True}),
        ("enforce", {}, {"x": 1}, {"key": {"x": 1}}, {"unique": True, "enforceUniquenessCheck": False}),
        ("descending", {}, {"x": 1}, {"key": {"x": -1}}, {}),
        ("sparse", {}, {"x": 1}, {"key": {"x": 1}, "sparse": True}, {}),
        ("hidden", {}, {"x": 1}, {"key": {"x": 1}, "hidden": True}, {}),
        ("partial", {}, {"x": 1}, {"key": {"x": 1}, "partialFilterExpression": {"x": 1}}, {}),
        ("capped", {"capped": True, "size": 10000}, None, None, {}),
        ("french", {"collation": {"locale": "fr"}}, None, None, {}),
        ("simple", {"collation": {"locale": "fr"}}, None, None, {"collation": {"locale": "simple"}}),
        ("view", {"viewOn": "items", "pipeline": []}, None, None, {}),
    ]:
        db.command({"create": name, **options})
        if values:
            db[name].insert_one(values)
        if index:
            command({"createIndexes": name, "indexes": [{"name": "idx", **index}]}, "shop")
        reply = command({"shardCollection": "shop." + name, "key": {"x": 1}, **extra})
        assert bool(db.client.config.collections.find_one({"_id": "shop." + name})) == bool(reply["ok"])
        if reply["ok"]:
            checks.append((name, list(db[name].list_indexes())))


def writes(conn, command, checks):
    col = conn.shop.orders
    cmd = {"shardCollection": "shop.orders", "key": {"x": 1}}
    command(cmd)
    original = conn.config.collections.find_one({"_id": "shop.orders"})
    for opts in [{}, {"unique": True}, {"key": {"x": "hashed"}}, {"key": {"y": 1}}]:
        command({**cmd, **opts})
    assert original == conn.config.collections.find_one({"_id": "shop.orders"})
    col.insert_many([{"_id": i, "x": i} for i in range(7)])
    for selector, update, multi in [
        ({"_id": 1}, {"$set": {"x": 10}}, False),
        ({"x": 2}, {"$unset": {"x": 1}}, False),
        ({"_id": 3}, {"$set": {"x": [2]}}, False),
        ({}, {"$set": {"x": 10}}, True),
        ({"_id": 1}, {"$inc": {"stock": 1}}, False),
    ]:
        command({"update": "orders", "updates": [{"q": selector, "u": update, "multi": multi}]}, "shop")
    command({"findAndModify": "orders", "query": {"x": 3}, "update": {"$set": {"x": 9}}}, "shop")
    command({"aggregate": "orders", "pipeline": [{"$out": "orders"}], "cursor": {}}, "shop")
    checks.append(list(col.find().sort("_id")))
    assert col.update_one({"_id": 1}, {"$set": {"x": 10}}).modified_count == 1
    checks.append(col.find_one_and_update({"_id": 3}, {"$unset": {"x": 1}}))
    with conn.start_session() as session:
        with session.start_transaction():
            col.update_one({"x": 2}, {"$set": {"x": 12}}, session=session)
            assert col.find_one({"_id": 2}, session=session)["x"] == 12
    for q in [
        {"createIndexes": "orders", "indexes": [{"key": {"y": 1}, "unique": True, "name": "y"}]},
        {"createIndexes": "orders", "indexes": [{"key": {"x": 1, "y": 1}, "name": "xy"}]},
        {"dropIndexes": "orders", "index": "x_1"},
        {"dropIndexes": "orders", "index": "xy"},
        {"dropIndexes": "orders", "index": "missing"},
        {"dropIndexes": "orders", "index": "*"},
        {"convertToCapped": "orders", "size": 4096},
    ]:
        command(q, "shop")
    # A failed collMod can advance the config chunk version while mongos
    # still has its earlier routing view. Isolate it from version comparisons.
    command({"shardCollection": "shop.protected", "key": {"x": 1}})
    command({"collMod": "protected", "index": {"name": "x_1", "hidden": True}}, "shop")
    checks.append(list(conn.shop.protected.list_indexes()))
    protected = conn.config.collections.find_one({"_id": "shop.protected"})
    assert conn.config.chunks.find_one({"uuid": protected["uuid"]})["lastmod"] == Timestamp(1, 2)
    command({"shardCollection": "shop.hashed", "key": {"x": "hashed"}})
    command({"dropIndexes": "hashed", "index": "x_hashed"}, "shop")
    command({"insert": "hashed", "documents": [{"x": [1]}]}, "shop")
    command({"shardCollection": "shop.nested", "key": {"x.a": 1, "y": 1}})
    values = [{"x": [{"a": 1}]}, {"x": {"a": [1]}}, {"x": {"a": {"z": [1]}}},
              {"x": 1}, {"y": [1]}, {"x": None}, {}]
    command({"insert": "nested", "ordered": False,
             "documents": [{"_id": i, **v} for i, v in enumerate(values)]}, "shop")
    command({"shardCollection": "shop.exclusive", "key": {"x": 1}, "unique": True})
    command({"insert": "exclusive", "documents": [{"x": 2}, {"x": 2}]}, "shop")


def timeseries(db, command, checks):
    options = {"timeField": "t", "metaField": "m", "granularity": "minutes"}
    for i, key in enumerate([{"m": 1}, {"m": "hashed"}, {"m.a": 1, "t": 1},
                             {"t": 1}, {"t": "hashed"}, {"t": 1, "m": 1}, {"other": 1}]):
        name = f"meter{i}"
        cmd = {"shardCollection": "shop." + name, "key": key}
        if i % 2:
            db.command({"create": name, "timeseries": options})
        else:
            cmd["timeseries"] = options
        result = command(cmd)
        if result["ok"]:
            checks.append((name, list(db[name].list_indexes()),
                           list(db["system.buckets." + name].list_indexes())))
            command(cmd)
    command({"getShardVersion": "shop.meter0", "fullMetadata": True})
    command({"shardCollection": "shop.system.buckets.meter0", "key": {"meta": 1}})
    command({"shardCollection": "shop.meter0", "key": {"m": 1}, "timeseries": {"timeField": "t"}})
    command({"insert": "meter0", "ordered": False, "documents": [
        {"t": datetime(2025, 1, 1), **d} for d in ({"m": [2]}, {"m": 1}, {})
    ]}, "shop")
    command({"drop": "meter1"}, "shop")
    assert db.client.config.collections.find_one({"_id": "shop.system.buckets.meter1"}) is None


def lifecycle(conn, command):
    config = conn.config
    command({"shardCollection": "shop.src", "key": {"x": 1}})
    src = config.collections.find_one({"_id": "shop.src"})
    command({"renameCollection": "shop.src", "to": "shop.dest"})
    dest = config.collections.find_one({"_id": "shop.dest"})
    assert config.collections.find_one({"_id": "shop.src"}) is None
    assert dest["uuid"] == src["uuid"] and dest["lastmodEpoch"] != src["lastmodEpoch"]
    command({"renameCollection": "shop.dest", "to": "other.dest"})
    command({"drop": "dest"}, "shop")
    assert config.collections.find_one({"_id": "shop.dest"}) is None
    assert config.chunks.find_one({"uuid": src["uuid"]}) is None
    command({"shardCollection": "retired.orders", "key": {"x": 1}})
    uid = config.collections.find_one({"_id": "retired.orders"})["uuid"]
    conn.drop_database("retired")
    assert config.collections.find_one({"_id": "retired.orders"}) is None
    assert config.chunks.find_one({"uuid": uid}) is None


def statistics(db, host, command, checks):
    for name in ("orders", "items", "view", "absent"):
        for opts in [{}, {"skip": 2, "limit": -3}, {"skip": 20}]:
            result = command({"count": name, **opts}, "shop")
            assert type(result["n"]) is int and type(result["shards"]["config"]) is int
    command({"count": "none"}, "absent")
    for name in ["orders", "items"]:
        result = db.command({"collStats": name})
        shard = result["shards"]["config"]
        assert result["count"] == shard["count"]
        checks.append((result["sharded"], result.get("primary"), result["nchunks"],
                       result["count"], result["nindexes"], shard["ns"]))
        result = db.command({"validate": name})
        checks.append((result["valid"], result["raw"]["config"]["valid"], result.get("nrecords")))
    result = db.command("dbStats")
    assert list(result["raw"]) == [host]
    for key in ("db", "objects", "collections", "views", "indexes"):
        assert result[key] == result["raw"][host][key], result
    command({"dataSize": "absent.log", "min": {"x": 1}}, "shop")
    for key in [{"x": "hashed"}, {"x": 1, "y": 1}]:
        name = "measure" + str(len(key))
        command({"shardCollection": "shop." + name, "key": key})
        db[name].insert_many([{"_id": i, "x": i, "y": i} for i in range(8)])
        for pattern in [key, {"x": 1}, {}]:
            reply = command({"dataSize": "shop." + name, "keyPattern": pattern,
                             "min": dict.fromkeys(key, MinKey()), "max": dict.fromkeys(key, MaxKey())}, "shop")
            checks.append((reply.get("size"), reply.get("numObjects")))
    for opts in [{}, {"estimate": True}, {"maxObjects": 2}, {"keyPattern": {"_id": 1}},
                 {"min": {"x": 2}, "max": {"x": 5}}, {"min": {"x": 2}}]:
        result = command({"dataSize": "shop.orders", **opts}, "shop")
        checks.append({k: result[k] for k in ["size", "numObjects", "estimate", "maxReached"] if k in result})


def verify(conn):
    checks = []
    for name, key in [
        ("orders", {"x": 1}), ("nested", {"x.a": 1, "y": 1}),
        ("exclusive", {"x": 1}), ("hashed", {"x": "hashed"}),
        ("system.buckets.meter0", {"meta": 1}),
        ("system.buckets.meter2", {"meta.a": 1, "control.min.t": 1}),
    ]:
        ns = "shop." + name
        row = conn.config.collections.find_one({"_id": ns})
        assert list(row["key"].items()) == list(key.items())
        assert isinstance(row["lastmodEpoch"], ObjectId) and isinstance(row["timestamp"], Timestamp)
        assert isinstance(row["uuid"], Binary) and row["uuid"].subtype == 4
        physical, = conn.shop.list_collections(filter={"name": name})
        assert physical["info"]["uuid"] == row["uuid"], name
        chunk, = conn.config.chunks.find({"uuid": row["uuid"]})
        assert chunk["shard"] == "config" and isinstance(chunk["_id"], ObjectId)
        assert chunk["history"] == [{"validAfter": chunk["onCurrentShardSince"], "shard": "config"}]
        assert chunk["min"] == dict.fromkeys(key, MinKey()) and chunk["max"] == dict.fromkeys(key, MaxKey())
        result = conn.admin.command({"getShardVersion": ns, "fullMetadata": True})
        assert result["versionEpoch"] == row["lastmodEpoch"]
        assert result["versionTimestamp"] == row["timestamp"]
        assert result["chunks"] == [[chunk["min"], chunk["max"]]]
        assert result["version"] == chunk["lastmod"]
        checks.append((name, result["version"]))
        checks.append((name, row["unique"], row["noBalance"], row.get("timeseriesFields"),
                       list(conn.shop[name].list_indexes())))
    for collection in [conn.shop.nested, conn.shop.orders]:
        checks.append(list(collection.find().sort("_id").batch_size(2)))
    return checks


def run(conn, host, address):
    checks = []
    command = capture(address, checks)
    options(command)
    indexes(conn.shop, command, checks)
    writes(conn, command, checks)
    timeseries(conn.shop, command, checks)
    lifecycle(conn, command)
    statistics(conn.shop, host, command, checks)
    return checks
