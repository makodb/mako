"""Partial measurement indexes, time-window predicates and mixed BSON types."""
from datetime import timedelta

from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import BUCKET, META, SIMPLE, WEAK
from timeseries_indexes_cases import PARTIAL, TTL, create, spec
from timeseries_measurements_cases import START, reading

DB = "timeseries_partial_indexes"


def filters():
    for v in [1, Int64(-2), Decimal128("1.25"), "abc", True, START, {"$eq": 2}, {"$gt": 0},
              {"$gte": 1.5}, {"$lt": 3}, {"$lte": 3}, {"$exists": True}, {"$gt": 0, "$lt": 8},
              {"$lte": 4, "$gte": 1}, {"$in": [4, 1, 1, 2]}, {"$in": [0]}]:
        yield {"n": v}
    for v in [START, {"$gt": START}, {"$gte": START}, {"$lt": START}, {"$lte": START},
              {"$exists": True}, {"$in": [START, START + timedelta(minutes=5)]},
              {"$lt": START + timedelta(minutes=5), "$gt": START}]:
        yield {"at": v}
    yield from [
        {}, {"site": None}, {"site": {"$in": [4, 2, 1]}}, {"site": 1, "n": 3},
        {"site": {"$gt": 1}, "n": {"$lt": 4}}, {"site.y": 1, "site.x": 2, "n": 3},
        {"n": 3, "x": 1}, {"n": 2, "x": 1, "site": 3}, {"n.x": 4}, {"at.x": 2},
        {"$and": [{"site": 1}, {"n": 3}]},
        {"$or": [{"site": 2}, {"n": 1}]}, {"$or": [{"n": 1}, {"n": 4}]},
        {"$or": [{"site.x": 2}, {"site": 3}]}, {"$or": [{"n": 1}, {"x": 2}], "y": {"$lt": 9}},
        {"site": 2, "$or": [{"n": 1}, {"site.z": 4}]},
    ]


def errors():
    for value in [None, {"$eq": None}, {"$lte": None}, {"object": 1}, [1, 2],
                  {"$regex": "^a"}, {"$ne": 4}, {"$mod": [3, 1]}, {"$exists": False},
                  {"$in": [None, 2]}, {"$in": [[1]]}, {"$in": []}, {"$type": "number"},
                  {"$type": 2}, {"$unknown": 9}]:
        yield {"n": value}, {}
    for f in [0, "x", False, None, [], {"at": 1}, {"at": {"$gte": "a"}}, {"$nor": [{"n": 2}]},
              {"site": {"$ne": 4}}, {"site": {"$exists": False}}]:
        yield f, {}
    for f in [{"n": "a"}, {"n": 2}, {"site": 3}, {"at": 1}]:
        for locale in [SIMPLE, WEAK]:
            yield f, {"collation": locale}
    for f in [{"n": 1}, {"n": None}, {"n": {"$type": 2}}, {"site": 4, "n": 3}]:
        yield f, {TTL: 400}


def documents():
    values = [0, 1, 3, {}, [], [2], "abc", True, START, {"x": 4}, -1, None]
    docs = [reading(i, seconds=i * 60, site=i, n=value) for i, value in enumerate(values)]
    docs.append(reading(12, site=12))
    return docs


def lookups(name, label, f):
    for coll in [name, BUCKET + name]:
        for size in [0, 101]:
            yield f"{label}-{coll}-{size}", {"listIndexes": coll, "cursor": {"batchSize": size}}, []
    for j, (query, opts) in enumerate([({}, {"hint": "extra"}), (f, {}), (f, {"hint": "extra"})]):
        yield f"{label}-{name}-find{j}", {
            "find": name, **opts, "filter": query, "projection": {"_id": 1},
            "sort": {"i": 1}, "batchSize": 2,
        }, []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, f in enumerate(filters()):
                name = f"meter{i}"
                series = META
                opts = {}
                if i % 7 == 2:
                    series = {**META, "bucketRoundingSeconds": 120, "bucketMaxSpanSeconds": 120}
                if i % 5 == 1:
                    opts = {"collation": WEAK}
                setup = [{"create": name, "timeseries": series, **opts}, {"insert": name, "documents": documents()}]
                idx = spec({"at": -1} if i % 2 else {"i": 1}, **{PARTIAL: f})
                records += capture_commands(address, client, DB, [
                    (name + "-index", setup, create(name, idx)), (name + "-again", [], create(name, idx)),
                ])
                records += capture_pipeline(address, client, DB, [], lookups(name, "before", f))
                later = [reading(13, 31, site=0, n=5), reading(14, 91, site=1, n=-1), reading(15, site=13, n=1)]
                records += capture_commands(address, client, DB, [
                    (name + "-append", [], {"insert": name, "documents": later}),
                ])
                records += capture_pipeline(address, client, DB, [], lookups(name, "after", f))
                records += capture_commands(address, client, DB, [
                    (name + "-drop", [], {"dropIndexes": name, "index": "extra"}),
                ])
            records += capture_commands(address, client, DB, (
                (f"error-{i}", [{"create": f"bad{i}", "timeseries": META}],
                 create(f"bad{i}", spec({"at": 1}, **{PARTIAL: f, **opts})))
                for i, (f, opts) in enumerate(errors())
            ))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_partial_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
