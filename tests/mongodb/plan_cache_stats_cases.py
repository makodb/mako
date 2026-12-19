"""Standalone $planCacheStats validation and classic plan cache transitions."""
from datetime import datetime
import re

from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "plan_cache_stats_probe"
NAME = "$planCacheStats"
BASE = {NAME: {}}
ROWS = [{"_id": i, "k": [i, i + 200], "n": 1} for i in range(1, 11)]
MULTI = {"k": {"$gte": 1, "$lte": 300}}
ID = {"$and": [{"$or": [{"_id": {"$gte": a, "$lt": b}} for a, b in [(1, 5), (6, 11)]]},
               {"_id": {"$lte": 10}}]}
SETUP = [
    {"dropDatabase": 1}, {"insert": "c", "documents": ROWS},
    {"createIndexes": "c", "indexes": [{"name": "candidate", "key": {"k": 1}}]},
    {"create": "v", "viewOn": "c", "pipeline": [{"$match": {"n": 2}}]},
    {"create": "alias", "viewOn": "c", "pipeline": []}, {"create": "empty"},
]
CLEAR = {"planCacheClear": "c"}
STABLE = [
    {"$project": {
        "version": 1, "isActive": 1, "works": 1, "worksType": 1, "createdFromQuery": 1,
        "indexFilterSet": 1,
        "sameShape": {"$eq": ["$queryHash", "$planCacheShapeHash"]},
        "hash": {"$type": "$queryHash"}, "key": {"$type": "$planCacheKey"},
        "created": {"$type": "$timeOfCreation"}, "size": {"$type": "$estimatedSizeBytes"},
        "solution": {"$type": "$solutionHash"}, "node": {"$type": "$host"},
        "stage": "$cachedPlan.stage", "scores": {"$size": "$candidatePlanScores"},
        "plans": {"$size": "$creationExecStats"},
    }},
    {"$sort": {"works": 1, "isActive": 1}},
]


def warm(filter_, kind="find", sort=None, projection=None):
    sort = {"sort": sort} if sort else {}
    projection = {"projection": projection} if projection else {}
    if kind == "find":
        return {"find": "c", "filter": filter_, "batchSize": 1000, **sort, **projection}
    pipeline = [{"$match": filter_}]
    if sort:
        pipeline.append({"$sort": sort["sort"]})
    if projection:
        pipeline.append({"$project": projection["projection"]})
    return aggregate(pipeline, 1000, "c")


def cases():
    for i, value in enumerate([
        None, True, False, 1, Int64(5), 1.25, Decimal128("1.5"), [], [1], "no", Binary(b"b"),
        {}, {"empty": {}}, {"includeQuery": 0}, {"allHosts": True, "other": 1},
        {"allHosts": False, "other": 1}, {"other": 1, "allHosts": True}, {"allHosts": 4, "other": 1},
        *[{"allHosts": x} for x in [None, True, False, [], {}, 0, Int64(1), "yes", 1.25, Decimal128("1")]],
    ]):
        for j, target in enumerate([1, "c", "missing"]):
            for strict in [False, True]:
                yield f"operand-{i}-{j}-{strict}", aggregate(
                    [{NAME: value}], 1, target, apiVersion="1", apiStrict=strict), []
    for i, target in enumerate(["c", "v", "alias", "missing", "system.views", "empty", "x.y", "a$b",
                                ".bad", "a\x00b", "x" * 260, ""]):
        for batch in [0, 1, 101]:
            yield f"namespace-{i}-{batch}", aggregate([BASE], batch, target), []
    for i, value in enumerate([{}, None, True, {"level": "bad"}, *[
        {"level": level} for level in ["local", "majority", "snapshot", "available", "linearizable"]
    ]]):
        for j, operand in enumerate([{}, 1, {"allHosts": True}]):
            yield f"concern-{i}-{j}", aggregate([{NAME: operand}], 1, "c", readConcern=value), []
    for i, stages in enumerate([
        [BASE, BASE], [{"$match": {}}, BASE], [{"$documents": [{}]}, BASE], [BASE, {NAME: []}],
        [BASE, {"$documents": []}], [{"$facet": {"one": [BASE]}}],
        [{"$facet": {"one": [{NAME: 1}]}}], [BASE, {"$facet": {"one": [BASE]}}],
        [BASE, {"$indexStats": {}}], [{"$indexStats": {}}, BASE], [BASE, {"$limit": -5}],
    ]):
        for target in [1, "c"]:
            yield f"placement-{i}-{target}", aggregate(stages, 1, target), []

    for i, (kind, query, sort, projection) in enumerate([
        (kind, query, sort, projection)
        for kind in ["find", "aggregate"]
        for query in [ID, MULTI]
        for sort, projection in [(None, None), (None, {"_id": 1}), *(
            [({"_id": 1}, None), ({"_id": -1}, {"_id": 0, "n": 1})] if query == ID else []
        )]
    ]):
        request = warm(query, kind, sort, projection)
        for n in range(4):
            yield f"cache-{i}-{n}", aggregate([BASE, *STABLE], 0, "c"), [CLEAR] + [request] * n
        yield f"clear-{i}", aggregate([BASE, *STABLE], 0, "c"), [CLEAR]
    setup = [CLEAR, warm(ID), warm(MULTI), warm(ID)]
    for n in [0, 1, 2, 3]:
        yield f"multiple-{n}", aggregate([BASE, *STABLE], n, "c"), setup if n == 0 else []
    for i, pipeline in enumerate([
        [{"$match": {"isActive": True}}, *STABLE],
        [{"$match": {"isActive": False}}, *STABLE],
        [{"$match": {"createdFromQuery.query.k": {"$exists": True}}}, *STABLE],
        [{"$group": {"_id": "$isActive", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
        [{"$project": {"scores": "$candidatePlanScores", "works": 1}}, {"$sort": {"works": 1}}],
        [{"$project": {"works": 1, "advanced": "$creationExecStats.nReturned",
                       "trial": "$creationExecStats.executionStages.works"}}, {"$sort": {"works": 1}}],
        [{"$count": "n"}],
    ]):
        yield f"statistics-{i}", aggregate([BASE, *pipeline], 1, "c"), []
    yield "stable-cache", aggregate([BASE, *STABLE], 1, "c"), [CLEAR]
    yield "after-clear", aggregate([BASE], 1, "c"), []
    for i, change in enumerate([
        {**CLEAR, "query": MULTI}, {**CLEAR, "query": ID}, {**CLEAR, "query": {"k": 1}},
        {"createIndexes": "c", "indexes": [{"name": "n", "key": {"n": 1}}]},
        {"dropIndexes": "c", "index": "n"},
        {"collMod": "c", "index": {"name": "candidate", "hidden": True}},
    ]):
        yield f"invalidate-{i}", aggregate([BASE, *STABLE], 0, "c"), [*setup, change]
    yield "late", aggregate([BASE], 0, "late"), [{"create": "late"}]
    yield "dropped", aggregate([BASE], 0, "c"), [{"drop": "c"}]


def capture(address, client):
    return capture_pipeline(address, client, DB, SETUP, cases())


def plan_cache_stats_cases(addresses, client):
    checked = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as conn:
            db = conn[DB]
            for change in SETUP:
                db.command(change)
            fingerprints = None
            for i in range(3):
                db.command(warm(MULTI))
                entry, = db.c.aggregate([BASE], batchSize=1)
                assert entry["isActive"] == (i > 0)
                assert isinstance(entry["timeOfCreation"], datetime)
                assert entry["host"] and entry["estimatedSizeBytes"] > 0
                assert entry["queryHash"] == entry["planCacheShapeHash"]
                keys = entry["planCacheShapeHash"], entry["planCacheKey"]
                assert all(re.fullmatch("[0-9A-F]{8}", key) for key in keys)
                if i:
                    assert keys == fingerprints
                fingerprints = keys
                assert entry["cachedPlan"]["inputStage"]["indexName"] == "candidate"
                assert entry["creationExecStats"][0]["executionStages"]["works"] == entry["works"]
            db.command(CLEAR)
            assert not list(db.c.aggregate([BASE]))
            db.command({"dropDatabase": 1})
    return checked + 4
