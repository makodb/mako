"""Chunk management against a real 8.0 config shard and the embedded router."""
import time

from bson import Int64, MaxKey, MinKey, Timestamp

from replica_group import poll
from retry_writes import send


def catalog(conn, name):
    ns = "shop." + name
    row = conn.config.collections.find_one({"_id": ns})
    chunks = list(conn.config.chunks.find({"uuid": row["uuid"]}).sort("min"))
    return row, chunks


def layout(conn, name):
    row, chunks = catalog(conn, name)
    key = row["key"]
    assert chunks[0]["min"] == dict.fromkeys(key, MinKey())
    assert chunks[-1]["max"] == dict.fromkeys(key, MaxKey())
    for left, right in zip(chunks, chunks[1:]):
        assert left["max"] == right["min"]
    for chunk in chunks:
        assert list(chunk["min"]) == list(chunk["max"]) == list(key)
        assert chunk["shard"] == "config"
        assert chunk["history"] == [{"shard": "config", "validAfter": chunk["onCurrentShardSince"]}]
    ns = row["_id"]
    conn.admin.command({"flushRouterConfig": ns})
    version = conn.admin.command({"getShardVersion": ns, "fullMetadata": True})
    assert version["versionEpoch"] == row["lastmodEpoch"] and version["versionTimestamp"] == row["timestamp"]
    assert version["version"] == max(c["lastmod"] for c in chunks)
    assert version["chunks"] == [[c["min"], c["max"]] for c in chunks]
    assert conn.shop.command({"collStats": name})["nchunks"] == len(chunks)
    return [(c["min"], c["max"], c["lastmod"], c.get("jumbo")) for c in chunks]


def capture(conn, address, checks):
    def command(q, db="admin"):
        reply = send(address, {**q, "$db": db})
        status = {k: reply[k] for k in ("code", "codeName", "ok", "collectionsharded") if k in reply}
        if not reply["ok"] and "_shardsvrValidateShardKeyCandidate" not in reply.get("errmsg", ""):
            status["errmsg"] = reply["errmsg"]
        if reply.get("code") == 13388:
            assert reply["ns"] == q["mergeChunks"] and reply["shardId"] == "config"
            row = conn.config.collections.find_one({"_id": reply["ns"]})
            wanted = reply["vWanted"]
            assert wanted["e"] == row["lastmodEpoch"] and wanted["t"] == row["timestamp"]
            status["received"] = reply["vReceived"]["v"]
            status["wanted"] = wanted["v"]
        checks.append((next(iter(q)), status))
        return reply
    return command


def explicit(conn, command, checks):
    ns = "shop.ranges"
    for q in [{"split": ns, "middle": {"x": 2}}, {"mergeChunks": ns},
              {"clearJumboFlag": ns}, {"mergeAllChunksOnShard": ns, "shard": "config"}]:
        command(q)
        command(q, "shop")
        command({**q, "writeConcern": {"w": 1}})
    command({"shardCollection": ns, "key": {"x": 1}})
    checks.append(layout(conn, "ranges"))
    for point in [2, -4, 9, None, "q", {"b": 1}, 2, MinKey(), MaxKey(), [1]]:
        command({"split": ns, "middle": {"x": point}})
    for extra in [{}, {"find": {}}, {"bounds": []}, {"middle": 1}, {"middle": {"y": 1}},
                  {"middle": {"x": 1}, "find": {"x": 1}}, {"find": {"x": {"$gt": 4}}},
                  {"find": {"x": {"$eq": 1}}}, {"find": {"x": 1}, "bounds": [{"x": 2}, {"x": 9}]}]:
        command({"split": ns, **extra})
    checks.append(layout(conn, "ranges"))
    for name in ("split", "clearJumboFlag", "mergeChunks"):
        for pair in [[{"x": 2}], [{"x": 2}, {"x": 9}], [{"x": 1}, {"x": 2}],
                     [{"x": 9}, {"x": 2}], [{"x": 2}, {"y": 9}], [{}, {}], [1, 2], True]:
            command({name: ns, "bounds": pair})
    for extra in [{"find": {}}, {"find": {"x": 2}}, {"find": {"y": 1}},
                  {"find": {"$and": [{"x": 1}, {"x": 1}]}}, {"find": {"x": [2]}}]:
        command({"clearJumboFlag": ns, **extra})
    _, before = catalog(conn, "ranges")
    command({"mergeChunks": ns, "bounds": [{"x": -4}, {"x": 8}]})
    assert catalog(conn, "ranges")[1] == before
    command({"mergeChunks": ns, "bounds": [{"x": -4}, {"x": 9}]})
    checks.append(layout(conn, "ranges"))
    for opts in [{}, {"shard": "other"}, {"shard": "config", "maxNumberOfChunksToMerge": "bad"},
                 {"shard": "config", "maxNumberOfChunksToMerge": 2}]:
        command({"mergeAllChunksOnShard": ns, **opts})
    checks.append(layout(conn, "ranges"))


def medians(conn, command, checks):
    for i, (key, values) in enumerate([
        ({"x": 1}, [1]), ({"x": 1}, [1] * 7 + [2, 3]), ({"x": 1}, [1, 2, 3] + [5] * 8),
        ({"x": 1}, [None, 1, 2, 3, "foo"]), ({"x": 1, "y": 1}, range(12)),
        ({"x": "hashed"}, range(12)), ({"_id": 1}, range(10)),
    ]):
        name = "median" + str(i)
        ns = "shop." + name
        command({"shardCollection": ns, "key": key})
        conn.shop[name].insert_many([{"_id": j, "x": v, "y": j} for j, v in enumerate(values)])
        for value in (1, 1, 99):
            command({"split": ns, "find": {"_id": value, "x": value, "y": 0}})
        checks.append(layout(conn, name))
    command({"shardCollection": "shop.manual", "key": {"x": "hashed"}})
    for x in [2, Int64(2), 1.0, None]:
        command({"split": "shop.manual", "middle": {"x": x}})
    checks.append(layout(conn, "manual"))
    command({"shardCollection": "shop.edges", "key": {"x": 1}})
    command({"split": "shop.edges", "middle": {"x": 42}})
    conn.shop.edges.insert_many([{"x": v} for v in range(14)])
    for a, b in [(42, MaxKey()), (MinKey(), 42)]:
        command({"split": "shop.edges", "bounds": [{"x": a}, {"x": b}]})
    checks.append(layout(conn, "edges"))


def refine(conn, command, checks):
    name = "districts"
    ns = "shop." + name
    cmd = {"refineCollectionShardKey": ns}
    command(cmd)
    command({**cmd, "key": {"x": 1}})
    db = conn.shop
    db[name].insert_one({"_id": 1, "x": 1, "y": 2})
    command({**cmd, "key": {"x": 1}})
    db[name].create_index("x")
    command({"shardCollection": ns, "key": {"x": 1}})
    for x in (1, 4, 9):
        command({"split": ns, "middle": {"x": x}})
    original, old = catalog(conn, name)
    for key in [{}, {"x": -1}, {"x": 1}, {"x": "hashed"}, {"x": 1, "y": 1},
                {"x": 1, "y": -1}, {"y": 1, "x": 1}, {"x": 1, "y": "hashed"}]:
        command({**cmd, "key": key})
    # Two unsupported candidate indexes reach the migration fences. The
    # only change on either failure is two increments to the newest version.
    old[-1]["lastmod"] = Timestamp(1, 10)
    assert catalog(conn, name) == (original, old)
    db[name].create_index([("x", 1), ("y", 1), ("z", 1)])
    for key in [{"x": 1, "y": 1}, {"x": 1, "y": 1, "z": 1}]:
        command({**cmd, "key": key})
        current, chunks = catalog(conn, name)
        assert current["key"] == key and current["lastmodEpoch"] != original["lastmodEpoch"]
        assert current["uuid"] == original["uuid"] and current["timestamp"] > original["timestamp"]
        old[-1]["lastmod"] = Timestamp(1, old[-1]["lastmod"].inc + 2)
        for previous, chunk in zip(old, chunks, strict=True):
            for field in ["_id", "lastmod", "onCurrentShardSince", "history"]:
                assert previous[field] == chunk[field]
        checks.append(layout(conn, name))
        original, old = current, chunks
    command({**cmd, "key": {"x": 1}})
    command({"dropIndexes": name, "index": "x_1"}, "shop")
    command({"update": name, "updates": [{"q": {"x": 1}, "u": {"$set": {"z": 1}}}]}, "shop")
    assert db[name].find_one() == {"_id": 1, "x": 1, "y": 2}
    for i, index in enumerate([{"sparse": True}, {"hidden": True}, {"unique": True}, {}]):
        target = "candidate" + str(i)
        command({"shardCollection": "shop." + target, "key": {"x": 1}})
        db[target].create_index([("x", 1), ("y", 1)], **index)
        if not index:
            db[target].insert_one({"x": 3, "y": [5]})
        command({"refineCollectionShardKey": "shop." + target, "key": {"x": 1, "y": 1}})
        checks.append(layout(conn, target))


def merge_eligible(conn, direct, command, checks):
    # Reduce the history windows on this disposable voter, then restore them.
    ns = "shop.eligible"
    command({"shardCollection": ns, "key": {"x": 1}})
    for x in (2, 5, 9, 13, 22):
        command({"split": ns, "middle": {"x": x}})
    command({"mergeChunks": ns, "bounds": [{"x": 2}, {"x": 9}]})
    merge = {"mergeAllChunksOnShard": ns, "shard": "config"}
    command(merge)
    _, chunks = catalog(conn, "eligible")
    assert len(chunks) == 5
    since = max(c["onCurrentShardSince"].time for c in chunks)
    restore = {}
    try:
        for key, value in [("minSnapshotHistoryWindowInSeconds", 0), ("transactionLifetimeLimitSeconds", 1)]:
            restore[key] = direct.admin.command({"setParameter": 1, key: value})["was"]
        poll(lambda: time.time() > since + 3)
        # Eligibility uses the primary's logical clock. An idle member may
        # have seen no new writes while wall time crossed the threshold.
        note = direct.admin.command({"appendOplogNote": 1, "data": {"merge": ns}})
        assert note["operationTime"].time > since + 1, note
        for limit in [2, 3, None]:
            command({**merge, **({"maxNumberOfChunksToMerge": limit} if limit else {})})
            checks.append(layout(conn, "eligible"))
        assert len(catalog(conn, "eligible")[1]) == 1
    finally:
        for key, value in restore.items():
            direct.admin.command({"setParameter": 1, key: value})


def run(conn, direct, address):
    checks = []
    command = capture(conn, address, checks)
    explicit(conn, command, checks)
    medians(conn, command, checks)
    refine(conn, command, checks)
    merge_eligible(conn, direct, command, checks)
    return checks


def verify(conn):
    return [(name, layout(conn, name)) for name in ("ranges", "median5", "districts", "eligible")]
