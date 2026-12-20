"""Filters evaluated on ordered keys, including residual and multikey plans."""
from datetime import datetime
from bson import Binary, Int64, Decimal128, Regex
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_expression_indexes_cases import normalize

DB = "explain_index_predicates"
VALUES = [
    None, 1, 2, Int64(2), Int64(3), 3.0, 4, 12.0, 1.25, Decimal128("5"),
    "", "fo", "foxy", "FOX", "bar", "z", Regex("foo"), True, False,
    datetime(2025, 1, 1), {}, Binary(b"bytes"), "foo", "food", "foodie", "apple",
]
EXTRA = [[2, "fx"], ["FOO", "foo"], [None, 1], [], [{}, 5], [2, 3.0]]
SHAPES = [(None, []), ({"k": 1}, []), ({"k": -1}, []), ({"k": 1}, EXTRA),
          ({"k": 1, "n": 1}, [])]
COVER = {"k": 1, "_id": 0}


def filters():
    for i, name in enumerate(["int", "long", "double", "decimal", "number", "string",
                              "null", "bool", "object", "array", "binData", ["int", "long"]]):
        yield f"type-{i}", {"k": {"$type": name}}
    for i, pair in enumerate([[2, 1], [2, 0], [3, 1]]):
        yield f"mod-{i}", {"k": {"$mod": pair}}
    for i, pattern in enumerate(["foo", "^fo", "^fo.*", "^fo|bar", "^fo.$", "^fo.*z",
                                 "^FO", "^fo.*$", "x$", "never", r"\Afo", "^"]):
        yield f"regex-{i}", {"k": {"$regex": pattern}}
    for i, pattern in enumerate(["foo", "^fo"]):
        yield f"options-{i}", {"k": {"$regex": pattern, "$options": "i"}}
    for i, inner in enumerate([{"$gt": 0}, {"$gte": 2, "$lt": 4}, {"$eq": "foo"}]):
        yield f"elem-{i}", {"k": {"$elemMatch": inner}}


def setup(name, key, extra):
    values = [*VALUES, *extra]
    rows = [{"_id": i, "k": v, "n": i} for i, v in enumerate(values)]
    yield {"insert": name, "documents": [*rows, {"_id": -1, "n": -1}]}
    if key:
        yield {"createIndexes": name, "indexes": [{"name": "by_k", "key": key}]}


def plans(name, changes):
    for i, (label, query) in enumerate(filters()):
        match = {"$match": query}
        for j, body in enumerate([
            {"find": name, "filter": query}, {"count": name, "query": query},
            aggregate([match], source=name), aggregate([match, {"$set": {"z": 1}}], source=name),
            {"find": name, "filter": query, "projection": COVER},
            aggregate([match, {"$project": COVER}], source=name),
            {"find": name, "filter": query, "skip": 1, "limit": 2},
            aggregate([match, {"$skip": 1}, {"$limit": 2}], source=name),
            {"count": name, "query": query, "skip": 1, "limit": 2},
        ]):
            level = "executionStats" if i % 2 else "allPlansExecution"
            yield f"{name}-{label}-{j}", changes, {"explain": body, "verbosity": level}
            changes = []


def results(name):
    for label, query in filters():
        yield f"{name}-{label}-rows", aggregate([{"$match": query}], 2, name), []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, schema in enumerate(SHAPES):
                name = f"rows{i}"
                commands = plans(name, list(setup(name, *schema)))
                records.extend(capture_commands(address, client, DB, commands, normalize, independent_setups=True))
                records.extend(capture_pipeline(address, client, DB, [], results(name)))
        finally:
            conn.drop_database(DB)
    return records


def explain_index_predicates_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
