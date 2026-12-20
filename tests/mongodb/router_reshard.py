"""Wire, catalog, data and failure checks for the single-owner resharding path."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone

from bson import Binary, Int64, MaxKey, MinKey

from replica_group import poll
from retry_writes import send
from router_chunks import capture, catalog, layout
from router_replacement import fast_placement, identity, prepare, replaced, state, timeout_error


def validation(conn, command, checks):
    name = "rs_validation"
    ns = "shop." + name
    previous = prepare(conn, name)
    wrong = Binary(b"x" * 16, 4)
    for target in [None, 1, "", "shop", "shop..bad", "config.a", "shop.untracked", "absent.c", ns]:
        for opts in [{}, {"key": {"y": 1}, "unique": True}]:
            command({"reshardCollection": target, **opts})
    for value in [None, 1, {}, {"x": 0}, {"x": -1}, {"x": "text"}, {"x": True},
                  {"x.": 1}, {"$x": 1}, {"x": "hashed", "y": "hashed"}]:
        command({"reshardCollection": ns, "key": value})
    for key, values in [
        ("unique", [False, True, 1]), ("forceRedistribution", ["true", False]),
        ("numInitialChunks", [0, 1.2, -2, Int64(4), False, "4"]),
        ("numSamplesPerChunk", [0, 100, "a"]),
        ("collation", [1, {}, {"locale": "simple"}, {"locale": "en"}, {"locale": 3}]),
        ("zones", [1, [2], [{}], [{"min": {}, "max": {}}]]),
        ("shardDistribution", [True, [], [{}], [{"shard": "missing"}],
                               [{"shard": "config", "min": {"x": 0}}]]),
        ("collectionUUID", [1, Binary(b"x" * 16), wrong, previous[0]]),
        ("reshardingUUID", [1, wrong]), ("_presetReshardedChunks", [[]]),
        ("writeConcern", [{"w": 1}]), ("readConcern", [{"level": "majority"}]),
        ("performVerification", [True]), ("toShard", ["config"]),
    ]:
        for value in values:
            command({"reshardCollection": ns, "key": {"x": 1}, key: value})
    for opts in [{}, {"numInitialChunks": 0}, {"numInitialChunks": -1},
                 {"numInitialChunks": 4}, {"shardDistribution": []}]:
        reply = command({"reshardCollection": ns, "key": {"y": 1}, **opts})
        assert not reply["ok"], reply
    assert identity(conn, name) == previous
    checks.append(state(conn, name))
    conn.shop[name].drop()


def replace(conn, name, key, **kwargs):
    before = identity(conn, name)
    conn.admin.command({"reshardCollection": "shop." + name, "key": key, **kwargs})
    replaced(conn, name, before)
    actual = catalog(conn, name)[0]["key"]
    assert list(actual.items()) == list(key.items())
    return state(conn, name)


def indexes(conn, checks):
    name = "rs_indexes"
    ns = "shop." + name
    old = prepare(conn, name)
    # Leave exactly two distinct sample boundaries for 12 rows.
    conn.shop[name].update_many({}, [{"$set": {"z": "$x"}}])
    before = list(conn.shop[name].find().sort("_id"))
    for key, options in [
        ({"z": 1}, {"numInitialChunks": 3, "collectionUUID": old[0]}),
        ({"z": 1}, {"numInitialChunks": 2, "forceRedistribution": True, "numSamplesPerChunk": 1}),
        ({"y": "hashed"}, {"numInitialChunks": 7}),
        ({"x": 1, "y": 1}, {"numInitialChunks": 2}),
        ({"_id": 1}, {"numInitialChunks": 1}),
    ]:
        checks.append(replace(conn, name, key, **options))
    assert list(conn.shop[name].find().sort("_id")) == before
    for hint, query in [("z_1", {"z": {"$gte": 6}}), ("y_hashed", {"y": 1}), ("x_1_y_-1", {"x": 3})]:
        matches = list(conn.shop[name].find(query).hint(hint).sort("_id"))
        assert matches
        checks.append((ns, hint, matches))
    # Reuse an index with the requested prefix. A second index with the
    # same leading fields must not be created when the prefix is suitable.
    conn.shop[name].create_index([("w", 1), ("x", 1)], name="ordered")
    checks.append(replace(conn, name, {"w": 1}, numInitialChunks=1))
    assert "w_1" not in conn.shop[name].index_information()


def failures(conn, command, checks):
    for name, index, options, expected in [
        ("rs_unique", [("x", 1), ("_id", 1)], {"unique": True}, 72),
        ("rs_conflict", [("y", -1)], {"name": "y_1"}, 86),
        ("rs_hidden", [("y", 1)], {"hidden": True, "name": "hidden"}, 72),
        ("rs_array", None, {}, 61),
    ]:
        ns = "shop." + name
        old = prepare(conn, name)
        coll = conn.shop[name]
        if index:
            coll.create_index(index, **options)
        else:
            coll.insert_one({"_id": 100, "x": 100, "y": [1, 2]})
        before = list(coll.find().sort("_id")), list(coll.list_indexes())
        reply = command({"reshardCollection": ns, "key": {"y": 1}, "numInitialChunks": 1})
        assert reply.get("code") == expected, reply
        poll(lambda: "reshardingFields" not in conn.config.collections.find_one({"_id": ns}))
        assert identity(conn, name) == old
        assert (list(coll.find().sort("_id")), list(coll.list_indexes())) == before
        checks.append(state(conn, name))
        coll.drop()


def ranges(conn, command, checks):
    name = "rs_ranges"
    ns = "shop." + name
    previous = prepare(conn, name)
    conn.admin.command({"addShardToZone": "config", "zone": "rs_west"})
    conn.admin.command({"updateZoneKeyRange": ns, "min": {"x": MinKey()},
                        "max": {"x": MaxKey()}, "zone": "rs_west"})
    lo, mid, hi = {"y": MinKey()}, {"y": 1}, {"y": MaxKey()}
    lower = {"min": lo, "max": mid, "zone": "rs_west"}
    upper = {"min": mid, "max": hi, "zone": "rs_west"}
    for opts in [
        {}, {"zones": [{**lower, "max": lo}]}, {"zones": [lower, lower]},
        {"zones": [{**lower, "min": {}}]}, {"zones": [{**lower, "min": {"x": MinKey()}}]},
        {"zones": [{**lower, "zone": "unassigned"}]},
    ]:
        reply = command({"reshardCollection": ns, "key": {"y": 1}, "numInitialChunks": 1, **opts})
        assert not reply["ok"], reply
    assert identity(conn, name) == previous
    checks.append(replace(conn, name, {"y": 1}, zones=[lower, upper], numInitialChunks=1))
    tags = list(conn.config.tags.find({"ns": ns}, {"_id": 0}).sort("min"))
    assert len(tags) == 2
    checks.append(tags)
    lower = {"min": {"x": MinKey()}, "max": {"x": 3}, "shard": "config"}
    upper = {"min": {"x": 3}, "max": {"x": MaxKey()}, "shard": "config"}
    for explicit in [[lower], [upper], [lower, {**upper, "min": {"x": 6}}],
                     [{"shard": "config"}, {"shard": "config"}],
                     [lower, {"shard": "config"}], [{**lower, "shard": "other"}]]:
        reply = command({"reshardCollection": ns, "key": {"x": 1}, "zones": [], "shardDistribution": explicit})
        assert not reply["ok"], reply
    checks.append(replace(conn, name, {"x": 1}, zones=[], shardDistribution=[lower, upper]))
    assert not conn.config.tags.find_one({"ns": ns})
    conn.admin.command({"removeShardFromZone": "config", "zone": "rs_west"})


def timeseries(conn, command, checks):
    name = "rs_series"
    ns = "shop." + name
    physical = "system.buckets." + name
    conn.shop.create_collection(name, timeseries={"timeField": "at", "metaField": "device"})
    conn.admin.command({"shardCollection": ns, "key": {"device": 1}})
    conn.shop[name].insert_one({"_id": 1, "at": datetime(2020, 1, 1, tzinfo=timezone.utc), "device": {"id": 5}})
    before = identity(conn, physical)
    command({"reshardCollection": ns, "key": {"missing": 1}, "numInitialChunks": 1})
    for key, translated in [({"device.id": 1}, {"meta.id": 1}), ({"at": 1}, {"control.min.at": 1})]:
        conn.admin.command({"reshardCollection": ns, "key": key, "numInitialChunks": 1})
        before = replaced(conn, physical, before)
        row, chunks = catalog(conn, physical)
        assert row["key"] == translated and len(chunks) == 1
        checks.append((row["key"], list(conn.shop[name].list_indexes()), conn.shop[name].find_one()))
    conn.shop[name].drop()


def cancel(conn, direct, address, checks):
    name = "rs_attempt"
    ns = "shop." + name
    initial = prepare(conn, name)
    seed = Binary(b"s" * 16, 4)
    request = {"reshardCollection": ns, "key": {"y": 1}, "numInitialChunks": 2,
               "reshardingUUID": seed, "$db": "admin"}
    with fast_placement(direct, 13000), ThreadPoolExecutor(max_workers=1) as worker:
        pending = worker.submit(send, address, request)
        poll(lambda: conn.config.collections.find_one({"_id": ns}).get("reshardingFields") or pending.done())
        assert not pending.done(), pending.result()
        job = conn.config.reshardingOperations.find_one({"ns": ns})
        assert job["userReshardingUUID"] == seed and job["ui"] == initial[0]
        checks.append((job["provenance"], job["reshardingKey"], job["numInitialChunks"]))
        for q, code in [
            (request, 50), ({**request, "numInitialChunks": 1}, 117),
            ({"reshardCollection": "shop.rs_ranges", "key": {"y": 1}, "numInitialChunks": 1}, 338),
            ({"abortUnshardCollection": ns}, 20),
        ]:
            result = send(address, {**q, "maxTimeMS": 500, "$db": "admin"})
            assert result.get("code") == code, (q, result)
            checks.append(timeout_error(result) if code == 50 else (code, result["codeName"], result["errmsg"]))
        conn.admin.command({"abortReshardCollection": ns})
        reply = pending.result()
        assert reply["code"] == 341
        checks.append((reply["codeName"], reply["errmsg"]))
    assert identity(conn, name) == initial
    assert conn.shop[name].count_documents({}) == 12
    conn.shop[name].drop()


def run(conn, direct, address):
    checks = []
    command = capture(conn, address, checks)
    with fast_placement(direct):
        validation(conn, command, checks)
        indexes(conn, checks)
        failures(conn, command, checks)
        ranges(conn, command, checks)
        timeseries(conn, command, checks)
    cancel(conn, direct, address, checks)
    return checks


def verify(conn):
    return [state(conn, name) for name in ("rs_indexes", "rs_ranges")]
