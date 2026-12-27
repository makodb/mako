"""create.idIndex validation, inheritance and version changes on rebuild."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline, normalize_collection_uuids
from collation_indexes_cases import SIMPLE, WEAK

DB = "identifier_options"
ID = {"key": {"_id": 1}, "name": "custom"}


def specifications():
    yield from [None, False, 1, [], "a", {}, {"v": 1}, {"key": ID["key"]}, {"name": "_id_"}]
    for name, values in {
        "v": [-1, 0, 1, Int64(1), 1.0, 1.2, 2, 3, 2**36, None, "2", True, Decimal128("2")],
        "key": [1, [], None, {}, {"foo": 1}, {"_id": 1, "x": 1}, {"$foo": 1}, {"": 1},
                {"other.path": -1}, {"a" * 2048: 1}],
        "name": [None, 42, True, {}, "", "*", "x\0y", "_id_", "custom", "id_1"],
        "collation": [None, 3, [], {}, {"locale": "bad"}, {"locale": "en"}, WEAK, SIMPLE],
        "ns": [None, 1, "a.b"], "_id": [False, 2],
        "unique": [True, False, None, "x"], "hidden": [False, True, 1],
        "sparse": [0, 1, None], "background": [0, True, "a"],
        "expireAfterSeconds": [0, "a", -1], "partialFilterExpression": [{}, 1],
        "storageEngine": [{}, "x"], "prepareUnique": [0, "x"], "dropDups": [0],
        "weights": [{}, 1], "clustered": [False, True], "wildcardProjection": [{"a": 1}],
        "unknown": [True],
    }.items():
        for value in values:
            yield {**ID, name: value}
    for direction in [-1, 0, 1, True, 1.0, Int64(1), Decimal128("1"), 1.5, 2, None,
                      "hashed", "text", "bad", {}, [], float("nan")]:
        yield {**ID, "key": {"_id": direction}}
    for version in [1, 2]:
        for spec in [WEAK, SIMPLE, {}]:
            yield {**ID, "v": version, "collation": spec}
    for key in [{"x": 1}, {"_id": -1}]:
        yield {**ID, "key": key, "unique": True}


def variants():
    for i, spec in enumerate(specifications()):
        for j, extra in enumerate([{}, {"collation": WEAK}]):
            yield f"s{i}_{j}", {"idIndex": spec, **extra}
    for i, extra in enumerate([
        {"viewOn": "base"}, {"autoIndexId": True}, {"autoIndexId": False},
        {"capped": True, "size": 4096}, {"capped": True},
        {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "1", "apiStrict": False},
    ]):
        for j, spec in enumerate([ID, {}, {**ID, "v": 1}]):
            yield f"mode{i}_{j}", {"idIndex": spec, **extra}


def commands():
    for label, options in variants():
        yield f"create-{label}", [], {"create": label, **options}
    for name in ["rebuild", "convert", "keep"]:
        yield f"init-{name}", [], {"create": name, "idIndex": {**ID, "v": 1}}
        yield f"same-{name}", [], {"create": name}
        yield f"again-{name}", [], {"create": name, "idIndex": ID}
        for i, fields in enumerate([{}, {"v": 1}, {"v": 2}, {"name": "alias"}, {"key": {"_id": -1}},
                                    {"sparse": True}, {"collation": WEAK}, {"collation": SIMPLE}]):
            yield f"ensure-{name}-{i}", [], {"createIndexes": name, "indexes": [{**ID, **fields}]}
        yield f"hide-{name}", [], {"collMod": name, "index": {"name": "_id_", "hidden": False}}
        yield f"drop-{name}", [], {"dropIndexes": name, "index": "_id_"}
        yield f"secondary-{name}", [], {"createIndexes": name, "indexes": [{"key": {"a": 1}, "name": "a"}]}
        yield f"modify-{name}", [], {"collMod": name, "validationLevel": "strict"}
    yield "clone", [], {"cloneCollectionAsCapped": "keep", "toCollection": "clone", "size": 16384}
    yield "rebuild", [], {"reIndex": "rebuild"}
    yield "convert", [], {"convertToCapped": "convert", "size": 16384}


def listings():
    for name in [name for name, _ in variants()] + ["rebuild", "convert", "keep", "clone"]:
        yield f"describe-{name}", {"listCollections": 1, "filter": {"name": name}}, []
        yield f"indexes-{name}", {"listIndexes": name, "cursor": {"batchSize": 1}}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        checked = capture_commands(address, client, DB, commands())
        catalog = capture_pipeline(address, client, DB, [], listings())
        return checked + normalize_collection_uuids(catalog)
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def identifier_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
