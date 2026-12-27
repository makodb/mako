"""Numeric wildcard indexes, their projections and maintained storage keys."""
from bson import Binary, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from validate_cases import normalize as normalize_validate


DB = "wildcard_indexes"
W = "$**"
ALL = {W: 1}
FIELD = {"a.$**": 1}


def index(name, key=ALL, label="w", api=None, **options):
    return {"createIndexes": name, "indexes": [{"key": key, "name": label, **options}], **(api or {})}


def definition_cases():
    for direction in [1, -1, 2, -4, 1.5, -0.5, 0, 1.0, Int64(-1), Decimal128("2.1"), float("inf"),
                      True, False, None, "a", "hashed", "2d", "2dsphere", [], {}]:
        for field in [W, "a.b.$**"]:
            yield {"key": {field: direction}}
    for key in [{"a": 1, W: 1}, {W: 1, "a": 1}, {"_id": 1, W: 1}, {"a": 1, **FIELD},
                {"a": 1, "a.b.$**": 1}, {"a.b": 1, **FIELD}, {"a.b": 1, "a.c.$**": 1},
                {"b": 1, **FIELD}, {**FIELD, "b": -1}, {"b": -1, **FIELD, "c": 1},
                {W: 1, **FIELD}, {**FIELD, W: 1}, {**FIELD, "b.$**": -1},
                {"$bad.$**": 1}, {"a.$**.f": 1}, {"a.$**.$**": 1}, {"a..$**": 1},
                {"a.b.$**": -1}, {"_id.$**": 1}, {"_fts": 1, **FIELD},
                {"a.0.$**": 1}, {".$**": 1}, {"f.$id.$**": 1}]:
        yield {"key": key}
    for option in ["hashed", "text", "2dsphere", "2d", "unknown", 0, True, [], None]:
        yield {"key": {"b": option, **FIELD}}
        yield {"key": {W: 1, "b": option}}
    for option in ["unique", "sparse", "prepareUnique", "hidden", "background"]:
        for flag in [True, False, 1, 0]:
            yield {option: flag}
    for value in [0, 30, 7.9, "xyz", None]:
        yield {"expireAfterSeconds": value}
    for value in [1, 2, 1.0, 2.0]:
        yield {"v": value}
    for opts in [{"partialFilterExpression": {"a": {"$gt": 1}}}, {"collation": {"locale": "simple"}},
                 {"api": {"apiVersion": "1", "apiStrict": True}}, {"unique": True, "sparse": True},
                 {"sparse": True, "expireAfterSeconds": 20}, {"key": FIELD, "unique": True},
                 {"key": {"b": 1, **FIELD}, "expireAfterSeconds": 5}]:
        yield opts


def projections():
    for p in [None, [], False, 1, "a", {}, {"a": 1}, {"a": -1}, {"a": 0, "_id": 1}, {"_id": 1}, {"_id": 0},
              {"a": 0, "b": 1}, {"a": 1, "b": 0}, {"a": 1, "a.b": 1}, {"a.b": 1, "a": 1}, {"a": {}},
              {"a": {"b": 1}}, {"a": {"b": True, "c": 0}}, {"a.b": 0, "a.c": 1}, {"a": None}, {"a": "foo"},
              {"a": "$s"}, {"a": [1]}, {"$test": 1}, {"a.$": 1}, {"a..b": 1}, {"": 1}, {"a.": 1},
              {"a": {"$slice": 1}}, {"b": {"$elemMatch": {"n": 1}}}, {"b": {"$meta": "textScore"}},
              {"a": {"$add": [1, 2]}}, {"a": 1, "b": True, "c": 4.0}, {"_id.x": 1}, {"a": 0, "_id.x": 1},
              {"a": {"b": {"c": 1}}, "a.b.c": 1}, {"a.$foo": 1}, {"a": {"$foo": 1}}, {"a": {W: 0}},
              {"a": 1, "_id": 0}, {"_id": True, "b": False}, {"a": 1, "b": {"c": True}}]:
        yield {"wildcardProjection": p}
    for k in [{"a": 1}, {"a": "hashed"}, FIELD, {"b": 1, **FIELD}, {"a": "text"}, ALL]:
        for p in [None, {}, {"b": 1}]:
            yield {"key": k, "wildcardProjection": p}
    for k in [{"a": 1, **ALL}, {**ALL, "a.b": -1}, {"a": 1, **ALL, "b": -1}, {"_id": 1, **ALL}]:
        for p in [{"b": 0}, {"_id": 0}, {"_id": 1}, {"a": 1}, {"a": 0}, {"a.b": 0}, {"a.b": 1},
                  {"a": {"b": 1}}, {"aa": 0}, {"b": 1}, {"a": 0, "b": 0}, {"a": 0, "b": 1},
                  {"a.b": 1, "a.c": 0}, {"a.b": 0, "a.c": 0}, {"c": 1}, {"_id": 0, "c": 1},
                  {"c": 0, "_id": 1}, {"a": True, "b": False}, {"a": 0, "a.b": 0}]:
            yield {"key": k, "wildcardProjection": p}


def catalog_cases():
    for i, opts in enumerate([
        {}, {"key": FIELD}, {"key": {"a.x.$**": -1}}, {"key": {"b": -1, **FIELD, "c": 1}},
        {"key": {W: 2}}, {"key": {W: Int64(-1)}}, {"key": {W: 1.0}}, {"hidden": True},
        {"background": True}, {"partialFilterExpression": {"b": {"$gte": 1}}},
        {"prepareUnique": True}, {"sparse": False}, {"wildcardProjection": {"a": True}},
        {"wildcardProjection": {"a": 0, "_id": 1}}, {"wildcardProjection": {"a": {"x": 1}}},
        {"key": {"b": 1, **ALL}, "wildcardProjection": {"b": 0}},
        {"key": {**ALL, "b": -1}, "wildcardProjection": {"a": 1}}, {"v": 2},
    ]):
        yield f"catalog_{i}", opts


def content():
    return [
        {}, {"a": 3}, {"a": None}, {"a": {}}, {"a": []}, {"a": [1, 1]}, {"a": [2, 2.0, 3]},
        {"a": [[1, 2], [1, 2], []]}, {"a": {"x": []}}, {"a": [{"x": 1}, {"x": 1}, {}]},
        {"a": {"x": [3], "z": 2}}, {"a": [{"x": [3], "z": 2}]}, {"a": {"x": 1, "y": 2}},
        {"a.b": 1}, {"a": {"x.d": 4}}, {"a": {"$weird": 1}}, {"a": {"$ref": "foo", "$id": 4}},
        {"a": 1, "b": [2]}, {"b": 3}, {"b": [1]}, {"a": [{"b": [3]}]}, {"a": {"x": "alpha"}, "b": 1},
        {"a": [1, Int64(1), Decimal128("1.0"), 1.0]}, {"a": [True, 1, None, False, "a", "b"]},
        {"a": [{"x": {"z": 4}, "b": 5}, None, [1, 2], 5, {}, [1.0, 2]]},
        {"a": {"x": [{}], "k": {"e": 1}}}, {"a": [[[1], [2]], [], [{}]]}, {"a": {}, "b": {}},
        {"a": [Timestamp(23, 12), Regex("x", "i"), ObjectId("12"*12), Binary(b"hello"), MinKey(), MaxKey()]},
        {"a": 3, "b": {"x": "aloha", "j": []}, "c": 3}, {"b": None}, {"b": {"x": [1, 2], "y": 2}},
        {"b": [{"x": 1}, {"x": 2}]}, {"b": {}, "a": {"x": None}}, {"a": 0, "c": [1, 2]},
        {"a": [{"x": 1, "u": 2}, [3, 4], 1, {"x": {"z": []}}], "b": 3, "c": 4},
        {"a": {"0": 1, "b": {"x": {}}}, "b": 2}, {"a": 1, "b": []}, {"a": {"x": [1, 1, None, 2]}},
    ]


WRITES = {
    "simple": {}, "field": {"key": FIELD}, "subfield": {"key": {"a.x.$**": 1}},
    "include": {"wildcardProjection": {"a.x": 1}}, "exclude": {"wildcardProjection": {"a.x": 0}},
    "nested": {"wildcardProjection": {"a": {"x": 1}}}, "id": {"wildcardProjection": {"_id": 1}},
    "id_more": {"wildcardProjection": {"_id": 1, "b": 0}},
    "prefix": {"key": {"b": 1, **FIELD}}, "suffix": {"key": {**FIELD, "b": -1}},
    "compound": {"key": {"b.x": 1, **FIELD, "c": -1}},
    "projected": {"key": {"b": 1, **ALL}, "wildcardProjection": {"b": 0}},
    "partial": {"partialFilterExpression": {"b": {"$gte": 1}}},
}


def writes():
    for label, opts in WRITES.items():
        name = f"content_{label}"
        yield f"create-{label}", [], index(name, **opts)
        for i, fields in enumerate(content()):
            yield f"insert-{label}-{i}", [], {"insert": name, "documents": [{"_id": i, **fields}]}
            yield f"keys-{label}-{i}", [], {"validate": name}
        yield f"replace-{label}", [], {"update": name, "updates": [
            {"q": {"_id": i}, "u": {"$set": {"a": {"x": [3, 4], "z": i}, "b": 1}}} for i in [0, 1, 4, 7, 12]
        ]}
        yield f"recheck-{label}", [], {"validate": name}
        yield f"delete-{label}", [], {"delete": name, "deletes": [{"q": {}, "limit": 0}]}
        yield f"empty-{label}", [], {"validate": name}
        yield f"again-{label}", [], {"insert": name, "documents": [{"_id": 100, "a": [1, 2]}]}
        yield f"last-{label}", [], {"validate": name}


def commands():
    for prefix, cases in [("definition", definition_cases()), ("projection", projections())]:
        for i, opts in enumerate(cases):
            for exist in [0, 1]:
                name = f"{prefix}_{i}_{exist}"
                yield name, [{"create": name}] if exist else [], index(name, **opts)
    for name, opts in catalog_cases():
        yield f"create-{name}", [], index(name, **opts)
    for i, opts in enumerate([
        {}, {"label": "other"}, {"key": FIELD}, {"key": FIELD, "label": "other"},
        {"wildcardProjection": {"a": 1}}, {"label": "other", "wildcardProjection": {"a": 1}},
        {"wildcardProjection": {"a": False}}, {"key": {W: -1}, "label": "other"},
        {"label": "other", "key": {"a": 1}}, {"label": "other", "key": {W: "text"}},
    ]):
        name = f"again_{i}"
        yield f"another-{i}", [index(name)], index(name, **opts)
    yield from writes()
    rows = [{"_id": i, **d} for i, d in enumerate(content())]
    for i, opts in enumerate([{}, {"key": FIELD}, {"wildcardProjection": {"a": 1}},
                              {"wildcardProjection": {"a": 0}}, {"partialFilterExpression": {"b": 1}}]):
        name = f"build_{i}"
        yield f"backfill-{i}", [{"insert": name, "documents": rows}], index(name, **opts)
        yield f"built-{i}", [], {"validate": name}
        yield f"hide-{i}", [], {"collMod": name, "index": {"name": "w", "hidden": True}}
        yield f"show-{i}", [], {"collMod": name, "index": {"name": "w", "hidden": False}}
        yield f"drop-{i}", [], {"dropIndexes": name, "index": "w"}


def listings():
    for name, _ in catalog_cases():
        for batch in [1, 2]:
            yield f"list-{name}-{batch}", {"listIndexes": name, "cursor": {"batchSize": batch}}, []
    for label in WRITES:
        name = f"content_{label}"
        yield f"rows-{label}", {"find": name, "sort": {"_id": 1}}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_commands(address, client, DB, commands(), normalize=normalize_validate)
        records += capture_pipeline(address, client, DB, [], listings())
        return records
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def wildcard_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
