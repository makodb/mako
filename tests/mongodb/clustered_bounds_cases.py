"""Record bounds can absorb comparisons that would reject a NaN in a residual filter."""
from bson import Decimal128, MaxKey, MinKey
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from clustered_collections_cases import NAMED
from collation_indexes_cases import WEAK

DB = "clustered_endpoints"
VALUES = [3, None, 1, MinKey(), -5, float("nan"), 0, float("inf"), "a", "b", False, MaxKey(),
          float("-inf"), Decimal128("1.2"), {"inner": 2}]
DOCS = [{"_id": v, "tag": n, "group": n % 3} for n, v in enumerate(VALUES)]
SETUP = [{"create": "c", "clusteredIndex": NAMED}, {"insert": "c", "documents": DOCS},
         {"createIndexes": "c", "indexes": [{"name": "by_group", "key": {"group": 1}}]}]
OPTS = [{}, {"hint": "tenant"}, {"hint": {"$natural": 1}}, {"hint": {"$natural": -1}},
        {"hint": "by_group"}, {"collation": WEAK}]
PROJECT = {"_id": 0, "tag": 1}


def queries():
    for op in ["$lt", "$lte", "$gt", "$gte"]:
        for value in [float("nan"), Decimal128("NaN"), 0, 3, float("-inf"), float("inf"), MinKey(), MaxKey()]:
            yield {"_id": {op: value}}
    yield from [{"_id": {"$gt": float("nan"), "$lt": 2}}, {"_id": {"$lt": 1, "$ne": 0}},
                {"_id": {"$gte": float("nan"), "$lte": float("inf")}},
                {"_id": {"$lt": 3}, "tag": {"$gte": 1}}, {"_id": {"$not": {"$lt": 3}}},
                {"_id": {"$in": [float("nan"), MinKey(), MaxKey(), 3]}},
                {"_id": {"$gt": MinKey(), "$lt": MaxKey()}},
                {"$and": [{"_id": {"$gte": -2}}, {"_id": {"$lt": 5}}]}]


def reads():
    for i, query in enumerate(queries()):
        for j, opts in enumerate(OPTS):
            yield f"find-{i}-{j}", {"find": "c", "filter": query, "projection": PROJECT, "batchSize": 2, **opts}, []
            pipeline = [{"$match": query}, {"$project": PROJECT}]
            yield f"aggregate-{i}-{j}", aggregate(pipeline, 2, "c", **opts), []


def commands():
    for i, q in enumerate(queries()):
        for j, opts in enumerate(OPTS):
            label = f"{i}-{j}"
            yield f"count-{label}", [], {"count": "c", "query": q, **opts}
            yield f"distinct-{label}", [], {"distinct": "c", "query": q, "key": "tag", **opts}
            yield f"modify-{label}", [], {"findAndModify": "c", "query": q, **opts,
                                          "update": {"$inc": {"n": 1}}, "fields": PROJECT}
            yield f"update-{label}", [], {"update": "c", "updates": [{"q": q, **opts,
                                         "multi": True, "u": {"$inc": {"n": 1}}}]}
    for i, q in enumerate(queries()):
        for j, opts in enumerate(OPTS[:3]):
            yield f"delete-{i}-{j}", [{"delete": "c", "deletes": [{"q": {}, "limit": 0}]},
                                      {"insert": "c", "documents": DOCS}], {
                "delete": "c", "deletes": [{"q": q, "limit": 0, **opts}],
            }


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_pipeline(address, client, DB, SETUP, reads())
            records += capture_commands(address, client, DB, commands())
            return records
        finally:
            conn.drop_database(DB)


def clustered_bounds_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
