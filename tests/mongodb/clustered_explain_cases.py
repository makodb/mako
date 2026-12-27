"""Clustered scan plans, physical range endpoints, filters and execution counters."""
from bson import Binary, Decimal128, Int64, MaxKey, MinKey, ObjectId, Timestamp
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import KEY, CLUSTER, NAMED
from clustered_reads_cases import DOCS
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale
from text_explain_cases import normalize

DB = "clustered_plans"
EXTRA = [True, {"cat": 2}, Decimal128("1.25"), Binary(b"key"), ObjectId("a" * 24), Timestamp(23, 1)]


def filters():
    for operand in [5, 88, None, True, "a", "A", {"cat": 1}, Int64(9), Decimal128("1.25"),
                    {"$eq": 5}, {"$in": [5]}, {"$in": [9, 1, 5]}, {"$in": [None, 5, False]},
                    {"$in": ["a", "É", "Zulu"]}, {"$in": [1, "a"]}, {"$in": []}, {"$in": [2, 2]},
                    {"$gt": 2}, {"$gte": 5}, {"$lt": 6}, {"$lte": 5}, {"$gt": 5, "$lt": 8},
                    {"$gt": 8, "$lte": 2}, {"$gt": "a"}, {"$lte": "b"}, {"$gt": {"cat": 1}},
                    {"$ne": 5}, {"$gte": 2, "$ne": 5}, {"$nin": [5, 6]}, {"$type": "number"},
                    {"$exists": True}, {"$mod": [2, 0]}, {"$not": {"$gt": 2}}]:
        yield {"_id": operand}
    yield from [{}, {"k": 1}, {"_id": 5, "k": 1}, {"_id": {"$lt": 6}, "k": 1},
                {"_id": {"$gt": 2, "$lte": 8}, "x": 2}, {"_id": {"$in": [1, 5]}, "k": 1},
                {"$or": [{"_id": 1}, {"_id": 5}]}, {"$expr": {"$gt": ["$_id", 5]}},
                {"$expr": {"$lte": ["$_id", 8]}}]


def find(name, query, opts):
    return {"find": name, "filter": query, **opts}


def plans(name, primary, override):
    for i, predicate in enumerate(filters()):
        for j, opt in enumerate([{}, {"sort": {"_id": -1}}, {"hint": primary}, {"hint": KEY},
                                 {"hint": {"$natural": -1}}, {"hint": {"$natural": 1}},
                                 {"collation": override}, {"collation": override, "sort": {"_id": -1}},
                                 {"sort": {"_id": 1}}, {"limit": 2}, {"skip": 2, "limit": 1}]):
            yield f"scan-{name}-{i}-{j}", find(name, predicate, opt)
    for i, predicate in enumerate([{}, {"_id": 5}, {"_id": {"$eq": 5}}, {"_id": {"$gt": 1}},
                                   {"k": 0}, {"_id": {"$in": [8, 5, 1]}}, {"_id": None}]):
        for j, opt in enumerate([
            {"projection": {"n": 1}}, {"projection": {"_id": 0, "n": 1}}, {"projection": {"n": 0}},
            {"projection": {"score": {"$add": ["$n", 2]}}}, {"projection": {"pos": {"$meta": "recordId"}}},
            {"returnKey": True}, {"showRecordId": True}, {"sort": {"n": -1}}, {"sort": {"k": 1}, "limit": 2},
            {"sort": {"k": -1}, "projection": {"n": 1}}, {"sort": {"n": 1}, "projection": {"n": 1}},
            {"sort": {"n": 1}, "returnKey": True}, {"sort": {"n": -1}, "skip": 1, "limit": 2},
            {"projection": {"n": 1}, "skip": 1, "limit": 2}, {"sort": {"$natural": -1}},
            {"sort": {"_id": -1}, "hint": {"$natural": 1}}, {"sort": {"_id": -1}, "hint": primary},
            {"projection": {"_id": 1}, "sort": {"_id": -1}, "hint": {"$natural": -1}},
        ]):
            yield f"output-{name}-{i}-{j}", find(name, predicate, opt)
    for i, value in enumerate([None, 1, {"cat": 2}, *EXTRA, MinKey(), MaxKey(), "b", float("nan"), float("inf")]):
        for j, op in enumerate(["$eq", "$gt", "$gte", "$lt", "$lte"]):
            yield f"endpoint-{name}-{i}-{j}", find(name, {"_id": {op: value}}, {})
    for i, opt in enumerate([{"hint": primary}, {"hint": "missing"}, {"hint": {"_id": -1}},
                             {"hint": "_id_"}, {"hint": {"k": 1}}, {"sort": {"n": 1}}]):
        yield f"hint-{name}-{i}", find(name, {"_id": 1}, opt)


def cases():
    for i, (spec, default, override) in enumerate([(CLUSTER, None, WEAK), (NAMED, WEAK, SIMPLE)]):
        name = f"c{i}"
        primary = spec.get("name", "_id_")
        setup = [{"create": name, "clusteredIndex": spec, **locale(default)}]
        yield f"empty-{i}", setup, {"explain": find(name, {"_id": {"$gte": 2}}, {}), "verbosity": "executionStats"}
        extra = [{"_id": value, "n": n + 100, "k": n % 3} for n, value in enumerate(EXTRA)]
        setup = [{"insert": name, "documents": [*DOCS, *extra]}]
        for index, (label, cmd) in enumerate(plans(name, primary, override)):
            mode = "executionStats" if index % 2 else "allPlansExecution"
            yield label, setup, {"explain": cmd, "verbosity": mode}
            setup = []
            if index % 7 == 0:
                yield "plan-" + label, [], {"explain": cmd, "verbosity": "queryPlanner"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def clustered_explain_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
