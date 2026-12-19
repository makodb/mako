"""Standalone Stable API metadata checks over a live catalog."""
from aggregation_replay import capture_commands, compare_pipeline

DATABASE = "api_catalog_probe"
OTHER = DATABASE + "_other"
COLLECTION = "api_catalog_items"
API = {"version": "1", "strict": True, "deprecationErrors": True}
BASE = {"validateDBMetadata": 1, "apiParameters": API, "db": DATABASE}
INDEXES = [
    {"name": "z_sparse", "key": {"x": 1}, "sparse": True},
    {"name": "ordinary", "key": {"a": 1}},
    {"name": "a_sparse", "key": {"b": -1}, "unique": True, "sparse": True},
    {"name": "filtered", "key": {"c": 1}, "partialFilterExpression": {"c": {"$gt": 0}}},
    {"name": "hidden", "key": {"d": -1}, "hidden": True},
    {"name": "ttl", "key": {"e": 1}, "expireAfterSeconds": 50000},
]


def cases():
    reset = [{"dropDatabase": 1}, {"dropDatabase": 1, "$db": OTHER}]
    yield "empty", reset, BASE
    yield "missing", [], {"validateDBMetadata": 1}
    yield "clean", [{"create": COLLECTION}], BASE
    yield "indexes", [{"createIndexes": COLLECTION, "indexes": INDEXES}], BASE
    yield "cross-db", [], {**BASE, "$db": "admin"}
    yield "cross-command", [], {**BASE, "$db": OTHER}
    yield "collection-only", [], {"validateDBMetadata": 1, "apiParameters": API, "collection": COLLECTION}
    for i, value in enumerate([
        None, [], 1, False, "v", {}, {"version": "1"}, {"strict": True}, {"deprecationErrors": True},
        {"strict": True, "version": "1"}, {"version": "1", "deprecationErrors": True},
        *[{**API, "version": v} for v in ["2", "invalid", "", "01", None, 1, [], {}, False]],
        *[{**API, k: v} for k in ("strict", "deprecationErrors") for v in [None, "s", 0, 1, [], {}, False, True]],
        {**API, "apiVersion": "1"}, {"unknown": True}, {"strict": 2, "unknown": True},
    ]):
        yield f"params-{i}", [], {**BASE, "apiParameters": value}
    for key, values in {
        "db": [DATABASE, OTHER, "no_db", None, True, 1, {}, [], "", "a.b", "a b", "a/b", "a\\b",
               'a"b', "a\x00b", "$", "$test", "ñ", "a:b", "a" * 63, "a" * 64],
        "collection": [COLLECTION, None, 1, {}, [], True, "", ".c", "abc", "c.", "$", "$abc", "bad name",
                       "a.b", "a..b", "a\x00b", "system.views", "x" * 256],
        "validateDBMetadata": [0, 1, None, "ok", True, {}, [], -1, 1.5],
        "unknown": [None, True], "help": [True, 1, 0, "yes", {}, None],
        "readConcern": [None, 1, {}, {"field": 1}, *[{"level": level} for level in
                        ["bad", "majority", "local", "available", "snapshot", "linearizable", 1]]],
        "writeConcern": [None, 1, {}, {"w": 1}, {"w": 0}],
        "maxTimeMS": [-1, 0, 30000, 0.5, "x", None],
        "comment": [{"k": 1}, None], "apiVersion": ["1", "2", "bad", 1],
        "apiStrict": [True, False, 1], "apiDeprecationErrors": [True, False],
    }.items():
        for i, value in enumerate(values):
            yield f"arg-{key}-{i}", [], {**BASE, key: value}
    for i, extra in enumerate([
        {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "1", "apiStrict": False},
        {"apiVersion": "1", "apiStrict": True, "unknown": 1},
        {"help": True, "apiParameters": None}, {"help": True, "unknown": 1},
        {"db": "a.b", "collection": ".c"}, {"db": "a b", "collection": ".c"},
        {"db": "missing", "collection": ""}, {"db": "missing", "collection": ".name"},
        {"unknown": 1, "readConcern": 1}, {"unknown": 1, "writeConcern": {}},
        {"apiParameters": {"strict": 1}, "writeConcern": {}},
        {"apiParameters": None, "maxTimeMS": -1}, {"db": 2, "apiParameters": {}},
        {"apiParameters": {"version": "2", "strict": True}, "collection": COLLECTION},
    ]):
        yield f"precedence-{i}", [], {**BASE, **extra}

    yield "second-db", [{"createIndexes": COLLECTION, "indexes": INDEXES[:1], "$db": OTHER}], {
        **BASE, "db": OTHER}
    yield "second-filter", [], {**BASE, "collection": COLLECTION}
    yield "drop-index", [{"dropIndexes": COLLECTION, "index": "z_sparse"}], BASE
    yield "clean-view", [{"create": "plain", "viewOn": COLLECTION, "pipeline": [{"$project": {"x": 1}}]}], BASE
    yield "strict-view", [{"create": "fill_view", "viewOn": COLLECTION, "pipeline": [
        {"$fill": {"output": {"x": {"value": 0}}}}]}], BASE
    for name in (COLLECTION, "plain", "fill_view", "absent"):
        for i, params in enumerate([API, {**API, "strict": False}, {"version": "2", "strict": True}]):
            yield f"view-{name}-{i}", [], {**BASE, "collection": name, "apiParameters": params}
    yield "view-dropped", [{"drop": "fill_view"}], BASE
    yield "collection-dropped", [{"drop": COLLECTION}], BASE
    yield "fresh", [{"create": COLLECTION}], BASE
    yield "cleared", reset, BASE


def capture(address, client):
    return capture_commands(address, client, DATABASE, cases())


def validate_metadata_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
