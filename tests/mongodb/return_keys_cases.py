"""Return index entries selected by ordinary, identifier and hashed scans."""
from bson import Decimal128, Int64

from aggregation_replay import capture_pipeline, compare_pipeline
from wildcard_indexes_cases import index

DB = "return_keys"
KEYS = {
    "simple": {"a": 1}, "descending": {"a": -1}, "compound": {"a": 1, "b": -1},
    "sub": {"nested.k": 1}, "hash": {"b": "hashed"}, "hash_other": {"b": "hashed", "n": 1},
    "partial": {"a": 1}, "sparse": {"a": 1}, "scalar": {"b": 1}, "wild": {"$**": 1},
}
OPTS = {"partial": {"partialFilterExpression": {"b": {"$gte": 1}}}, "sparse": {"sparse": True}}
ROWS = [{"_id": i, "n": i, "b": i % 3, "nested": {"k": i + 10}, **d} for i,d in enumerate([
    {}, {"a": None}, {"a": 1}, {"a": 3}, {"a": [1, 3]}, {"a": [3, 4]}, {"a": [2, 2, 3]},
    {"a": []}, {"a": {"x": 9}}, {"a": "key"}, {"a": [[], 3]}, {"a": Decimal128("4.25")},
    {"a": Int64(5)}, {"a": -0.0}, {"a": True}, {"a": 3.0}, {"a": "x" * 200}, {"a": [2, 4, 5]},
])]


def setup():
    yield {"insert": "plain", "documents": ROWS}
    for name, key in KEYS.items():
        yield {"insert": name, "documents": ROWS}
        yield index(name, key, **OPTS.get(name, {}))


def cases():
    for name in ["plain", "simple", "compound"]:
        for i, hint in enumerate([{}, {"hint": "_id_"}, {"hint": {"_id": 1}},
                                  {"hint": {"$natural": 1}}, {"hint": {"$natural": -1}}]):
            for j, q in enumerate([{}, {"_id": 3}, {"a": 3}, {"b": 2}, {"_id": {"$in": [4, 7]}},
                                   {"_id": {"$gte": 3, "$lt": 8}}]):
                for k, opts in enumerate([{}, {"projection": {"b": 1}, "batchSize": 3},
                                          {"sort": {"n": -1}, "limit": 5}, {"sort": {"_id": 1}, "skip": 1}]):
                    yield f"ordinary-{name}-{i}-{j}-{k}", {
                        "find": name, "filter": q, "returnKey": True, **hint, **opts
                    }, []
    for name, key in KEYS.items():
        field = next(iter(key))
        if name == "wild":
            field = "a"
        for i, value in enumerate([1, 3, None, {"$gte": 1}, {"$in": [1, 3, 5]}, {"$exists": True}]):
            for j, opts in enumerate([{}, {"projection": {"n": 1, "_id": 0}}, {"batchSize": 3},
                                     {"sort": {"_id": -1}}, {"sort": {"n": 1}, "batchSize": 1},
                                     {"sort": {field: -1}, "limit": 4}, {"singleBatch": True, "batchSize": 2},
                                     {"projection": {"n": 0}, "skip": 2, "limit": 3}]):
                for h, hint in enumerate(["w", key]):
                    yield f"hint-{name}-{i}-{j}-{h}", {
                        "find": name, "filter": {field: value}, "hint": hint, "returnKey": True, **opts,
                    }, []
    for i in ["plain", "simple", "hash"]:
        for j, value in enumerate([True, False, 1, "true", [], {}, None]):
            yield f"option-{i}-{j}", {"find": i, "returnKey": value, "limit": 2}, []
        for j, opts in enumerate([{"singleBatch": True}, {"projection": {"_id": 0}},
                                  {"apiVersion": "1", "apiStrict": True}, {"hint": "missing"},
                                  {"showRecordId": True}, {"batchSize": 0}]):
            yield f"flag-{i}-{j}", {"find": i, "filter": {"a": 3}, "returnKey": True, **opts}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def return_keys_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
