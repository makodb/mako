"""Exercise durable sharding changes and coordinator commands over the wire."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager

from bson import Binary, Int64, ObjectId, Timestamp
from replica_group import poll
from retry_writes import send
from router_chunks import capture, catalog, layout

MINIMUM = "reshardingMinimumOperationDurationMillis"
INTERVAL = "reshardingDelayBeforeRemainingOperationTimeQueryMillis"
CONTROLS = ("abortMoveCollection", "abortUnshardCollection", "abortReshardCollection",
            "cleanupReshardCollection", "commitReshardCollection")


@contextmanager
def fast_placement(direct, delay=350):
    # Both settings belong to mongod. Keep the normal defaults outside
    # this test, including after failures.
    previous = {}
    try:
        for key, value in [(MINIMUM, delay), (INTERVAL, 100)]:
            previous[key] = direct.admin.command({"setParameter": 1, key: value})["was"]
        assert previous == {MINIMUM: 300000, INTERVAL: 30000}, previous
        yield
    finally:
        for key, value in previous.items():
            direct.admin.command({"setParameter": 1, key: value})


def identity(conn, name):
    row, chunks = catalog(conn, name)
    info, = conn.shop.list_collections(filter={"name": name})
    assert info["info"]["uuid"] == row["uuid"]
    assert all(chunk["uuid"] == row["uuid"] for chunk in chunks)
    assert "reshardingFields" not in row
    return row["uuid"], row["lastmodEpoch"], row["timestamp"]


def prepare(conn, name):
    ns = "shop." + name
    conn.admin.command({"shardCollection": ns, "key": {"x": 1}})
    conn.shop[name].insert_many([{"_id": i, "x": i, "y": i % 3} for i in range(12)])
    conn.shop[name].create_index([("x", 1), ("y", -1)])
    conn.admin.command({"split": ns, "middle": {"x": 6}})
    return identity(conn, name)


def replaced(conn, name, previous):
    current = identity(conn, name)
    assert all(x != y for x, y in zip(previous, current))
    assert conn.config.chunks.count_documents({"uuid": previous[0]}) == 0
    assert conn.config.collections.count_documents({"uuid": previous[0]}) == 0
    return current


def state(conn, name):
    ns = "shop." + name
    row, chunks = catalog(conn, name)
    stats = conn.shop.command({"collStats": name})
    sharded = not row.get("unsplittable", False)
    assert stats["sharded"] == sharded and stats["nchunks"] == len(chunks)
    if not sharded:
        assert stats["primary"] == "config" and row["key"] == {"_id": 1} and len(chunks) == 1
    identity(conn, name)
    return (ns, sharded, row["key"], layout(conn, name), list(conn.shop[name].list_indexes()),
            list(conn.shop[name].find().sort("_id")))


def unshard(conn, command, checks):
    name = "singleowner"
    ns = "shop." + name
    for action in ("unshardCollection", *CONTROLS):
        for q in [{action: ns}, {action: 1}, {action: ns, "other": 1},
                  {action: ns, "writeConcern": {"w": 1}}, {action: ns, "allowImplicitCollectionCreation": False}]:
            command(q)
        command({action: ns}, "shop")
    previous = prepare(conn, name)
    for action in CONTROLS:
        command({action: ns})
    for value in (1, "absent", ""):
        command({"unshardCollection": ns, "toShard": value})
        assert identity(conn, name) == previous
    command({"configureCollectionBalancing": ns, "enableAutoMerger": False, "chunkSize": 2})
    command({"unshardCollection": ns, "toShard": "config"})
    current = replaced(conn, name, previous)
    row, _ = catalog(conn, name)
    assert row["enableAutoMerge"] is False and row["maxChunkSizeBytes"] == 2 * 1024 * 1024
    checks.append(state(conn, name))
    for query in [
            {"unshardCollection": ns}, {"unshardCollection": ns, "toShard": "bad"},
            {"split": ns, "middle": {"_id": 4}}, {"clearJumboFlag": ns, "find": {"_id": 4}},
            {"mergeAllChunksOnShard": ns, "shard": "config"}, {"balancerCollectionStatus": ns},
            {"configureCollectionBalancing": ns, "chunkSize": 1}, {"setAllowMigrations": ns, "allowMigrations": False},
            {"moveRange": ns, "toShard": "config", "min": {"_id": 1}},
            {"moveChunk": ns, "to": "config", "find": {"_id": 1}},
            {"refineCollectionShardKey": ns, "key": {"_id": 1, "x": 1}},
            {"shardCollection": ns, "key": {"y": 1}}]:
        command(query)
    assert current == identity(conn, name)
    command({"shardCollection": ns, "key": {"x": 1}})
    after = identity(conn, name)
    assert after[0] == current[0] and all(x != y for x, y in zip(after[1:], current[1:]))
    checks.append(state(conn, name))
    name = "zonedowner"
    ns = "shop." + name
    previous = prepare(conn, name)
    command({"updateZoneKeyRange": ns, "zone": "west", "min": {"x": 0}, "max": {"x": 6}})
    command({"unshardCollection": ns})
    assert identity(conn, name) == previous
    checks.append(state(conn, name))
    conn.shop[name].drop()


def timeout_error(reply):
    # mongos may expire locally or include a remote request id, endpoint
    # and absolute deadline. Validate the reason before discarding those.
    assert reply.get("code") == 50 and reply.get("codeName") == "MaxTimeMSExpired", reply
    message = reply["errmsg"]
    assert message == "operation exceeded time limit" or (
        message.startswith("Request ") and " timed out, deadline was " in message and "RemoteCommand" in message
    ), reply
    return reply["codeName"]


def controls(conn, direct, address, checks):
    name = "cancelplacement"
    ns = "shop." + name
    previous = prepare(conn, name)
    with fast_placement(direct, 10000), ThreadPoolExecutor(max_workers=1) as worker:
        pending = worker.submit(send, address, {"unshardCollection": ns, "$db": "admin"})
        poll(lambda: conn.config.collections.find_one({"_id": ns}).get("reshardingFields") or pending.done())
        assert not pending.done(), pending.result()
        marker = conn.config.collections.find_one({"_id": ns})["reshardingFields"]
        assert marker["provenance"] == "unshardCollection"
        assert marker["donorFields"]["reshardingKey"] == {"_id": 1}
        for q, db, code in [
            ({"unshardCollection": ns}, "admin", 50),
            ({"unshardCollection": ns, "toShard": "config"}, "admin", 117),
            ({"setAllowMigrations": ns, "allowMigrations": False}, "admin", 50),
            ({"configureCollectionBalancing": ns, "chunkSize": 2}, "admin", None),
            ({"split": ns, "middle": {"x": 3}}, "admin", None),
            ({"refineCollectionShardKey": ns, "key": {"x": 1, "y": 1}}, "admin", 50),
            ({"createIndexes": name, "indexes": [{"name": "z_1", "key": {"z": 1}}]}, "shop", 338),
            ({"drop": name}, "shop", 50),
        ]:
            attempt = send(address, {**q, "maxTimeMS": 400, "$db": db})
            assert attempt.get("code") == code, (q, attempt)
            checks.append((next(iter(q)), attempt["ok"], attempt.get("codeName")))
        assert not pending.done(), pending.result()
        wrong = send(address, {"abortReshardCollection": ns, "$db": "admin"})
        assert wrong.get("code") == 20, wrong
        conn.admin.command({"abortUnshardCollection": ns})
        result = pending.result()
        assert result.get("code") == 341, result
        checks.append((wrong["code"], result["codeName"], result["errmsg"]))
    # The increment depends on which phase was cancelled. Check advancement,
    # the range endpoints and the physical identity separately.
    assert identity(conn, name) == previous
    parts = layout(conn, name)
    assert max(p[2].inc for p in parts) > 2
    checks.append([(lo, hi) for lo, hi, _, _ in parts])
    assert conn.shop[name].count_documents({}) == 12
    conn.shop[name].drop()

    name = "timedowner"
    ns = "shop." + name
    previous = prepare(conn, name)
    with fast_placement(direct, 4500):
        reply = send(address, {"unshardCollection": ns, "maxTimeMS": 800, "$db": "admin"})
        checks.append(timeout_error(reply))
        poll(lambda: conn.config.collections.find_one({"_id": ns}).get("reshardingFields"))
        conn.shop[name].insert_one({"_id": 42, "x": 42})
        conn.admin.command({"commitReshardCollection": ns})
        poll(lambda: conn.config.collections.find_one({"_id": ns}).get("unsplittable"))
        poll(lambda: "reshardingFields" not in conn.config.collections.find_one({"_id": ns}))
    replaced(conn, name, previous)
    assert conn.shop[name].count_documents({}) == 13
    checks.append(state(conn, name))


def routing_metadata(command):
    ts = Timestamp(1, 2)
    shard = {"e": ObjectId(), "t": ts, "v": ts}
    database = {"lastMod": 1, "timestamp": ts}
    for base, db in [({"ping": 1}, "admin"), ({"find": "singleowner"}, "shop"),
                     ({"unshardCollection": "missingdb.unknown"}, "admin")]:
        for opts in [
            {"shardVersion": None}, {"shardVersion": [ts, ObjectId()]},
            {"shardVersion": {"t": ts}}, {"shardVersion": {"v": 7}},
            {"shardVersion": {**shard, "i": False}}, {"shardVersion": {**shard, "v": None}},
            {"databaseVersion": 5}, {"databaseVersion": {"uuid": 1}},
            {"databaseVersion": {"lastMod": Int64(1)}}, {"databaseVersion": {"lastMod": 1}},
            {"databaseVersion": {**database, "uuid": Binary(b"0" * 16)}},
            {"databaseVersion": {**database, "timestamp": "x"}}, {"databaseVersion": None},
            {"databaseVersion": database}, {"shardVersion": {**shard, "i": ts}},
            {"databaseVersion": {**database, "uuid": Binary(b"0" * 16, 4)}, "shardVersion": shard},
            {"databaseVersion": 1, "shardVersion": 1}, {"shardVersion": 1, "databaseVersion": 1},
            {"allowImplicitCollectionCreation": False}, {"mayBypassWriteBlocking": "true"},
            {"mayBypassWriteBlocking": False},
        ]:
            command({**base, **opts}, db)


def run(conn, direct, address):
    checks = []
    command = capture(conn, address, checks)
    with fast_placement(direct):
        unshard(conn, command, checks)
    controls(conn, direct, address, checks)
    routing_metadata(command)
    return checks


def verify(conn):
    return [state(conn, name) for name in ("singleowner", "timedowner")]
