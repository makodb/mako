"""Compare portable $collStats fields and validate each server's own counters."""
from itertools import product

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline, run


DATABASE = "stats_stage_probe"
STORAGE = {"storageStats": {}}
COUNT = {"count": {}}
PORTABLE = {"$project": {
    "ns": 1, "count": 1, "hostType": {"$type": "$host"}, "clockType": {"$type": "$localTime"},
    "size": "$storageStats.size", "documents": "$storageStats.count",
    "avg": "$storageStats.avgObjSize", "indexes": "$storageStats.nindexes",
    "scale": "$storageStats.scaleFactor", "capped": "$storageStats.capped",
    "builds": "$storageStats.indexBuilds", "orphans": "$storageStats.numOrphanDocs",
}}


def stats(spec):
    return {"$collStats": spec}


def cases():
    options = [{}, COUNT, STORAGE, {**COUNT, **STORAGE},
               {"storageStats": {"scale": 2}, **COUNT}, {"storageStats": {"scale": 1024}},
               {"count": None}, {"storageStats": None}]
    for (index, spec), source, batch in product(enumerate(options), ("left", "empty", "missing", "view"), (0, 1, 101)):
        yield f"portable-{index}-{source}-{batch}", aggregate([stats(spec), PORTABLE], batch, source), []
    for index, spec in enumerate([None, [], True, 1, "text", {"unknown": {}}, {"count": 1}, {"count": False},
                                  {"count": {"x": 1}}, {"storageStats": "yes"}, {"storageStats": {"scale": -1}},
                                  {"storageStats": {"scale": "x"}}, {"storageStats": {"scale": 0.2}},
                                  {"storageStats": {"unknown": 1}}]):
        yield f"validation-{index}", aggregate([stats(spec), PORTABLE]), []
    for index, pipeline in enumerate([
        [{"$match": {}}, stats({})], [stats({}), stats({})],
        [stats(COUNT), {"$match": {"count": {"$gt": 1}}}, {"$project": {"count": 1}}],
        [stats(COUNT), {"$group": {"_id": None, "n": {"$sum": "$count"}}}],
        [stats(COUNT), {"$count": "sources"}],
        [stats(COUNT), {"$project": {"count": 1}}, {"$unionWith": "left"}],
        [stats(COUNT), {"$project": {"count": 1}}, {"$lookup": {"from": "left", "localField": "count",
                                                                 "foreignField": "_id", "as": "matching"}}],
    ]):
        yield f"pipeline-{index}", aggregate(pipeline, 1), []
    yield "collectionless", aggregate([stats(COUNT)], 1, 1), []
    yield "stable", aggregate([stats(COUNT), PORTABLE], 1, apiVersion="1", apiStrict=True), []
    yield "hint", aggregate([stats(COUNT), PORTABLE], 1, hint="missing"), []
    for index, option in enumerate([
        {"scale": None}, {"scale": True}, {"scale": 2.8}, {"waitForLock": False},
        {"waitForLock": 1}, {"numericOnly": True}, {"numericOnly": 1}, {"verbose": "bad"},
        {"verbose": True}, {"scale": 0}, {"scale": 3, "waitForLock": True},
    ]):
        yield f"option-{index}", aggregate([stats({"storageStats": option}), PORTABLE], 1), []
    for index, source in enumerate(["", ".bad", "a\x00b", "a$b"]):
        yield f"namespace-{index}", aggregate([stats(COUNT), PORTABLE], 1, source), []
    yield "histograms-type", aggregate([stats({"latencyStats": {"histograms": "x"}})]), []
    yield "query-options", aggregate([stats({"queryExecStats": {"foo": 1}})]), []
    yield "later-insert", aggregate([stats(COUNT), PORTABLE], 0), [
        {"insert": "left", "documents": [{"_id": 4, "key": "four"}]}]
    yield "later-drop", aggregate([stats(COUNT), PORTABLE], 0), [{"drop": "left"}]


def read_stats(db, command, between):
    result = run(db, command, between)
    if between or command["pipeline"][0] != stats({"storageStats": {"waitForLock": False}}):
        return result
    # Both servers may omit storage statistics on a busy nonblocking read.
    # Retry only this exact response so we still compare the full idle result.
    busy = {"ok": 1.0, "batches": [1, 0], "rows": [
        {"ns": f"{DATABASE}.left", "hostType": "string", "clockType": "date"}]}
    for _ in range(2):
        if result != busy:
            break
        result = run(db, command, between)
    return result


def capture(address, client):
    setup = [
        {"dropDatabase": 1},
        {"insert": "left", "documents": [{"_id": i, "key": str(i)} for i in (1, 2, 3)]},
        {"createIndexes": "left", "indexes": [{"key": {"key": 1}, "name": "key_1"}]},
        {"create": "empty"},
        {"create": "view", "viewOn": "empty", "pipeline": []},
    ]
    return capture_pipeline(address, client, DATABASE, setup, cases(), execute=read_stats)


def coll_stats_stage_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as connection:
            db = connection[DATABASE]
            db.live.insert_one({"_id": 1, "name": "test"})
            row, = db.live.aggregate([stats({**STORAGE, **COUNT})])
            assert row["host"] and row["ns"] == f"{DATABASE}.live" and row["count"] == 1
            storage = row["storageStats"]
            assert storage["count"] == 1 and storage["size"] == storage["avgObjSize"]
            assert storage["totalSize"] == storage["storageSize"] + storage["totalIndexSize"]
            assert list(storage["indexSizes"]) == ["_id_"] and storage["nindexes"] == 1
    return count + 1
