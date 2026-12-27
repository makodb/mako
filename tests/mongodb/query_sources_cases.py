"""Standalone query shape diagnostics with default query sampling settings."""
from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "query_sources_probe"
SETTINGS = "$querySettings"
STATS = "$queryStats"
SAMPLES = "$listSampledQueries"
SETUP = [
    {"dropDatabase": 1}, {"insert": "c", "documents": [{"_id": 1, "k": 1}, {"_id": 2, "k": 2}]},
    {"create": "v", "viewOn": "c", "pipeline": []}, {"find": "c", "filter": {"k": 1}},
    aggregate([{"$match": {"k": 2}}], 2, "c"),
]
TYPES = [None, True, False, "x", 0, Int64(9), 2.5, Decimal128("1.25"), [], [1], Binary(b"test")]


def options(stage):
    yield from [*TYPES, {}, {"unknown": 1}, {"unknown": None}, {"allHosts": True}, {"namespace": "db.c"}]
    if stage == SETTINGS:
        yield from ({"showDebugQueryShape": value} for value in [*TYPES, {}, {"k": 1}])
        yield {"showDebugQueryShape": 1, "extra": False}
        yield {"extra": False, "showDebugQueryShape": 1}
    if stage == STATS:
        fields = [*TYPES, {}, {"unknown": 1}, {"hmacKey": "bad"}, {"algorithm": "none"},
                  {"algorithm": "bad"}, {"algorithm": 1}, {"algorithm": None}, {"algorithm": "hmac-sha-256"},
                  {"algorithm": "none", "hmacKey": Binary(bytes(33), 8)}]
        for key in [*TYPES, {}, b"abc", Binary(bytes(16), 4), *[Binary(bytes(n), 8) for n in [0, 1, 31, 32, 33, 128]]]:
            fields.append({"algorithm": "hmac-sha-256", "hmacKey": key})
        for value in fields:
            yield {"transformIdentifiers": value}


def cases(admin):
    for stage in [SETTINGS, STATS, SAMPLES]:
        prefix = f"{'admin' if admin else 'local'}-{stage}"
        base = {stage: {}}
        for i, value in enumerate(options(stage)):
            for target in [1, "c"]:
                for strict in [True, False]:
                    yield f"{prefix}-value-{i}-{target}-{strict}", aggregate(
                        [{stage: value}], 1, target, apiVersion="1", apiStrict=strict), []
        for i, spec in enumerate([
            {"hint": "missing"}, {"hint": {"$natural": -1}}, {"allowDiskUse": True}, {"comment": "diagnostic"},
            {"apiVersion": "1", "apiDeprecationErrors": True}, {"collation": {"locale": "simple"}},
            *[{"writeConcern": w} for w in [{"w": 1}, {}, None]],
            *[{"readConcern": rc} for rc in [None, 1, {}, *[{"level": l} for l in [
                "invalid", "local", "majority", "available", "linearizable", "snapshot"]]]],
        ]):
            yield f"{prefix}-option-{i}", aggregate([base], 1, 1, **spec), []
        for i, steps in enumerate([
            [base], [base, base], [base, {stage: 2}], [{"$match": {}}, base],
            [{"$documents": [{}]}, base], [base, {"$documents": []}], [base, {"$limit": -1}],
            [base, {"$count": "n"}], [base, {"$facet": {"all": [], "sizes": [{"$count": "n"}]}}],
            [{"$facet": {"branch": [base]}}], [{"$facet": {"branch": [{stage: 2}]}}],
            [{"$unionWith": {"coll": "c", "pipeline": [base]}}],
            [{"$unionWith": {"coll": "c", "pipeline": [{stage: 2}]}}],
            [base, {"$sort": {"a": 1}}, {"$limit": 5}],
            [base, {"$group": {"_id": None, "n": {"$sum": 1}}}],
            [base, {"$unionWith": {"pipeline": [{"$documents": [{"x": 4}, {"x": 2}, {"x": 3}]}]}},
             {"$sort": {"x": -1}}],
        ]):
            for target in [1, "c"]:
                for batch in [0, 1]:
                    yield f"{prefix}-stages-{i}-{target}-{batch}", aggregate(steps, batch, target), []
        if not admin:
            for target in ["v", "unknown", "", ".bad", "a\x00b"]:
                yield f"{prefix}-namespace-{target}", aggregate([base], 0, target), []
                yield f"{prefix}-namespace-bad-{target}", aggregate([{stage: 1}], 0, target), []
            yield f"{prefix}-union", aggregate([base, {"$unionWith": "c"}, {"$sort": {"_id": 1}}], 1, 1), []


def capture(address, client):
    return (capture_pipeline(address, client, DB, SETUP, cases(False)) +
            capture_pipeline(address, client, "admin", [], cases(True)))


def query_sources_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
