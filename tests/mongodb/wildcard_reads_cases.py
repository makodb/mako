"""Wildcard plan expansion, path bounds, projection eligibility and hints."""
from bson import Decimal128, Int64, Regex

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from wildcard_indexes_cases import ALL, FIELD, W, index

DB = "wildcard_reads"
INDEXES = {
    "all": {}, "descending": {"key": {W: -1}}, "field": {"key": FIELD},
    "sub": {"key": {"a.x.$**": 1}},
    "include": {"wildcardProjection": {"a.x": 1, "b": True}},
    "exclude": {"wildcardProjection": {"a.x": 0, "b": False}},
    "with_id": {"wildcardProjection": {"_id": True, "a": 1}},
    "prefix": {"key": {"b": 1, **FIELD}},
    "suffix": {"key": {**FIELD, "b": -1}},
    "both": {"key": {"b": 1, **FIELD, "c": -1}},
    "projected": {"key": {"b": 1, **ALL}, "wildcardProjection": {"b": 0}},
    "partial": {"partialFilterExpression": {"b": {"$gte": 2}}},
    "hidden": {"hidden": True},
}
ROWS = [{"_id": i, **fields} for i, fields in enumerate([
    {}, {"a": {}}, {"a": []}, {"a": [None, 3, 5]}, {"a": None}, {"a": 4, "b": "hi"},
    {"a": [{"x": 3}, 2, [3, 4]]}, {"a": {"x": 1}}, {"a": 3}, {"b": 2}, {"a": [{}]},
    {"a": [[]]}, {"a": [["a", "b"]]}, {"a": {"x": 3, "y": 3}, "b": 2}, {"a": {"x": [1, 2]}, "b": 2},
    {"a": [{"x": 3}, {"x": 4}], "b": 1, "c": 5}, {"a": [1, 1.0, 2], "b": 2, "c": True},
    {"a": {"x": "hello", "t": 3}, "b": None}, {"a": "Hello", "b": 3},
    {"a": {"x": {"y": 7}}, "b": 3}, {"a": {"x": {}}, "b": 2, "c": "y"},
    {"a": 2, "b": 2, "c": 4}, {"a": 3, "b": 2, "c": 5}, {"a": 3, "b": 3, "c": 5},
    {"a": {"0": {"x": 8}}, "b": 3}, {"a": Int64(9)}, {"a": Decimal128("4.0")},
    {"a": {"z": 2}, "b": 1}, {"a": 3, "d": [{"k": "first"}, {"k": "second"}]},
    {"b": 3, "d": {"k": "first"}}, {"a": [3, 4, 3], "b": 2, "d": {"k": "word" * 30}},
])]


def setup():
    for name, opts in INDEXES.items():
        yield {"insert": name, "documents": ROWS}
        yield index(name, **opts)


def common():
    return [
        {}, {"_id": 1}, {"x": 1}, {"b": 2}, {"c": 5}, {"a": 3}, {"a": 2}, {"a": 22}, {"a": "Hello"},
        {"a": {"$gte": 2}}, {"a": {"$gt": 1, "$lt": 4}}, {"a": {"$in": [1, 3]}}, {"a.x": 3},
        {"a.x": {"$lte": 3}}, {"a.x.y": 7}, {"a.y": 3}, {"a.z": 2}, {"a.t": 3},
        {"a": {"$exists": True}}, {"a.x": {"$exists": True}}, {"b": {"$exists": True}},
        {"a": None}, {"a": {"$ne": 2}}, {"a": {"$size": 2}}, {"a": {"x": 1}}, {"a": {}}, {"a": []},
        {"b": 2, "a": 3}, {"a": 3, "b": 2}, {"b": 2, "a.x": 3}, {"b": 2, "c": 5},
        {"b": 2, "a": {"$gt": 2}, "c": 5}, {"b": {"$gte": 2}, "a": 3},
        {"a": 3, "c": {"$exists": True}}, {"a.x": 3, "a.y": 3}, {"d.k": "word" * 30},
        {"d.k": "first"}, {"a": {"$elemMatch": {"x": 3}}}, {"a": {"$elemMatch": {"$gt": 3}}},
    ]


def predicates():
    for value in [
        True, False, Int64(3), Decimal128("4.0"), -2, 3.0, Regex("hello", "i"), [3], [3, 4],
        {"$lt": 5}, {"$lte": None}, {"$gte": None}, {"$ne": None}, {"$nin": [1, 3]},
        {"$in": [1, None]}, {"$in": [{}, []]}, {"$in": [[3, 4], 2]}, {"$in": []},
        {"$exists": False}, {"$type": "array"}, {"$type": "object"}, {"$type": "number"},
        {"$type": "null"}, {"$type": "string"}, {"$mod": [2, 1]}, {"$regex": "^H"},
        {"$all": [3, 5]}, {"$not": {"$eq": None}}, {"$not": {"$gt": 1}}, {"$bitsAllSet": 2},
    ]:
        yield {"a": value}
    yield from [{"a.0": 3}, {"a.1.x": 4}, {"a.0.x": 3}, {"a.0.x": 8}, {"a.x.0": 1},
                {"$or": [{"a": 3}, {"b": 2}]}, {"$or": [{"a": 2}, {"a": 4}]},
                {"$and": [{"a.x": {"$gt": 0}}, {"a.x": {"$lt": 4}}]}]


def reads():
    for name, opts in INDEXES.items():
        for i, q in enumerate(common()):
            spec = {"find": name, "filter": q, "projection": {"_id": 1}, "sort": {"_id": 1}}
            for j, hint in enumerate([{}, {"hint": "w"}, {"hint": opts.get("key", ALL)}]):
                yield f"query-{name}-{i}-{j}", {**spec, **hint}, []
        if name in ("all", "descending", "field"):
            for i, q in enumerate(predicates()):
                spec = {"find": name, "filter": q, "projection": {"_id": 1}, "sort": {"_id": 1}}
                for j, hint in enumerate([{}, {"hint": "w"}]):
                    yield f"predicate-{name}-{i}-{j}", {**spec, **hint}, []
        if name in ("all", "descending", "field", "prefix", "suffix", "both"):
            for i, q in enumerate([{"a": 3}, {"a.x": {"$gt": 0}}, {"a": {"$gte": 1}},
                                   {"a": {"$in": [2, 3]}}, {"b": 2, "a": 3}, {"b": 2}, {"d.k": "first"}]):
                spec = {"find": name, "filter": q, "hint": "w", "batchSize": 2, "projection": {"_id": 1}}
                for j, sort in enumerate([{}, {"a": 1}, {"a": -1}, {"b": 1, "a": 1}]):
                    yield f"ordered-{name}-{i}-{j}", {**spec, "sort": sort}, []
                yield f"key-{name}-{i}", {**spec, "returnKey": True}, []


def commands():
    for name in ["all", "prefix", "exclude", "field"]:
        for i,q in enumerate(common()):
            yield f"count-{name}-{i}", [], {"count": name, "query": q, "hint": "w"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_pipeline(address, client, DB, list(setup()), reads())
        records += capture_commands(address, client, DB, commands())
        return records
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def wildcard_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
