"""Check physical scan order, sizes and catalog counters through capped conversions."""
from bson import Decimal128, Int64, MaxKey, MinKey
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import CLUSTER, NAMED
from collation_indexes_cases import WEAK
import collection_stats_cases as collection_stats
import database_hash_cases as database_hash
import database_stats_cases as database_stats

DB = "clustered_metrics"
SCHEMAS = {
    "regular": {},
    "rolling": {"capped": True, "size": 16384, "max": 12},
    "keyed": {"clusteredIndex": CLUSTER},
    "named": {"clusteredIndex": NAMED},
    "locale": {"clusteredIndex": NAMED, "collation": WEAK},
    "empty": {"clusteredIndex": CLUSTER},
}
DOCS = [{"_id": value, "n": i, "s": "λ" * (7 * i)} for i, value in enumerate(
    [11, 4, 3, 12, "Z", "b", "a", False, None, Decimal128("3.5"), {"code": 1}])]


def seed():
    yield {"dropDatabase": 1}
    for name, options in SCHEMAS.items():
        yield {"create": name, **options}
        if name != "empty":
            yield {"insert": name, "documents": DOCS}
            yield {"createIndexes": name, "indexes": [{"name": "by_n", "key": {"n": 1}}]}


def ranges(name):
    yield {}
    # The reference process can exit on a bounded scan with non-simple
    # cluster collation. The Mako-only storage test covers this case.
    if name == "locale":
        return
    for pattern in [None, 1, -1, 0, 3.5, Decimal128("1.2"), "hashed", True]:
        opts = {} if pattern is None else {"keyPattern": {"_id": pattern}}
        for lo, hi in [(MinKey(), MaxKey()), (3, 11), (4, 3), ("Z", "b")]:
            yield {"min": {"_id": lo}, "max": {"_id": hi}, **opts}
    for field in ["n", "s"]:
        for key in [1, -1]:
            yield {"min": {field: 0}, "max": {field: 8}, "keyPattern": {field: key}}


def check(phase, setup, names):
    yield phase + "-all", setup, {"dbHash": 1}
    for i, selection in enumerate([[], ["absent"], ["rolling", "keyed", "empty"], names[::-1]]):
        yield f"{phase}-hash-{i}", [], {"dbhash": 1, "collections": selection}
    for i, opts in enumerate([{}, {"scale": 3}, {"freeStorage": True}]):
        yield f"{phase}-db-{i}", [], {"dbStats" if i else "dbstats": 1, **opts}
    for name in names:
        yield f"{phase}-{name}-hash", [], {"dbHash": 1, "collections": [name]}
        for i, scale in enumerate([1, 7, 1024]):
            yield f"{phase}-{name}-stats-{i}", [], {"collStats" if i else "collstats": name, "scale": scale}
        for i, bounds in enumerate(ranges(name)):
            if phase == "changed" and i > 0:
                break
            for j, opts in enumerate([{}, {"maxObjects": 2}, {"maxSize": 100}, {"estimate": True}]):
                command = {"dataSize" if j else "datasize": f"{DB}.{name}", **bounds, **opts}
                yield f"{phase}-{name}-size-{i}-{j}", [], command


def cases():
    names = list(SCHEMAS)
    yield from check("fresh", list(seed()), names)
    yield from check("capped", [
        {"cloneCollectionAsCapped": "named", "toCollection": "copy", "size": 16384},
        {"convertToCapped": "keyed", "size": 16384},
        {"convertToCapped": "regular", "size": 16384},
    ], ["copy", "keyed", "regular"])
    changes = []
    for name in ["rolling", "keyed", "regular", "named", "copy", "locale"]:
        changes += [
            {"insert": name, "documents": [{"_id": x, "s": str(x)} for x in [-1, 19, 0, -3]]},
            {"update": name, "updates": [{"q": {"_id": 4}, "u": {"$set": {"n": 16}}}]},
        ]
    yield from check("changed", changes, [*names, "copy"])


def normalize(db, command, reply):
    if not reply.get("ok"):
        return
    op = next(iter(command)).lower()
    if op == "dbhash":
        database_hash.normalize(reply, {c["name"]: c["info"]["uuid"] for c in db.list_collections()})
    elif op == "datasize":
        assert isinstance(reply["millis"], Int64) and reply["millis"] >= 0
        reply["millis"] = Int64(0)
    elif op == "dbstats":
        database_stats.summary(reply, True)
        for key in database_stats.PHYSICAL:
            if key in reply:
                reply[key] = 0.0
    elif op == "collstats":
        collection_stats.summary(reply)
        reply.pop("wiredTiger", None)
        reply["indexDetails"] = {}
        reply["indexSizes"] = dict.fromkeys(reply["indexSizes"], 0)
        for key in collection_stats.PHYSICAL:
            if key in reply:
                reply[key] = 0


def capture(address, client):
    records = capture_commands(address, client, DB, cases(), normalize)
    for record in records:
        record["normalizeMetrics"] = True
    return records


def clustered_metrics_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
