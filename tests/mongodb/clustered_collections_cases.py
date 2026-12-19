"""Clustered collection specifications, ordered catalog replies and TTL changes."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline, normalize_collection_uuids
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale

DB = "clustered_collections"
KEY = {"_id": 1}
CLUSTER = {"key": KEY, "unique": True}
NAMED = {**CLUSTER, "name": "tenant"}
STRICT = {"apiVersion": "1", "apiStrict": True}


def inputs():
    for spec in [None, 0, 1, 2, False, True, -0.1, "x", {}, [], [1], {"key": KEY},
                 {"unique": True}, {"name": "test"}, KEY, CLUSTER, NAMED]:
        yield {"clusteredIndex": spec}
    fields = [
        ("v", [None, True, -1, 0, 1, 1.5, 2.5, Int64(2), Decimal128("2.00"), 3, "2", {}]),
        ("key", [0, None, "", [], {}, {"x": 1}, {"x.y": 1}, {"_id": -1}, {"_id": "hashed"},
                 {"_id": True}, {"_id": 1.0}, {"_id": Int64(1)}, {"_id": Decimal128("1")},
                 {"_id": 1, "x": 1}, {"_id": "text"}]),
        ("unique", [None, 0, 1, 2, False, True, -1.5, Int64(1), Decimal128("1"), [], {}, "true"]),
        ("name", [None, 0, True, "", "x\x00y", "x.y", "_id_", "*", "$x", "é", {}, []]),
    ]
    for field, values in fields:
        for value in values:
            yield {"clusteredIndex": {**CLUSTER, field: value}}
    for field in ["other", "collation", "expireAfterSeconds", "clustered", "hidden", "sparse", "background"]:
        yield {"clusteredIndex": {**CLUSTER, field: 1}}
    for opts in [
        {"capped": True, "size": 4096}, {"size": 1}, {"max": 20}, {"capped": True}, {"capped": False},
        {"viewOn": "base"}, {"autoIndexId": False}, {"autoIndexId": True}, {"idIndex": {}},
        {"idIndex": {"key": KEY, "name": "same"}}, {"validator": {"n": 1}}, *map(locale, [SIMPLE, WEAK]),
        {"validationLevel": "off", "validationAction": "warn"}, {"validator": 4}, {"size": 0},
    ]:
        yield {"clusteredIndex": NAMED, **opts}
    for value in [None, False, {}, [], "off", "10", -1, -0.9, 0, 11, 1.5, Int64(35), Decimal128("2.5"),
                  float("nan")]:
        yield {"expireAfterSeconds": value}
        yield {"clusteredIndex": CLUSTER, "expireAfterSeconds": value}


def commands():
    for i, opts in enumerate(inputs()):
        for j, api in enumerate([{}, STRICT]):
            name = f"spec_{i}_{j}"
            yield name, [], {"create": name, **opts, **api}
    for i, opts in enumerate([
        {}, {"clusteredIndex": CLUSTER}, {"clusteredIndex": NAMED, "expireAfterSeconds": 30, **locale(WEAK)},
    ]):
        name = f"ttl{i}"
        yield f"ttl-create-{i}", [], {"create": name, **opts}
        for j, n in enumerate([1, "off", "off", -1, 0, 1.25, True, None, [], {}, "unknown",
                               Decimal128("3.2"), float("nan"), Int64(5)]):
            for k, api in enumerate([{}, STRICT]):
                yield f"ttl-modify-{i}-{j}-{k}", [], {"collMod": name, "expireAfterSeconds": n, **api}


def catalogs():
    for i, spec in enumerate([CLUSTER, NAMED, {**CLUSTER, "key": {"_id": 1.0}}]):
        for j, collation in enumerate([None, WEAK]):
            for k, opts in enumerate([{}, {"expireAfterSeconds": 123}, {"autoIndexId": True},
                                      {"validator": {"k": {"$type": "string"}}, "validationLevel": "moderate"}]):
                name = f"catalog_{i}_{j}_{k}"
                setup = [{"create": name, "clusteredIndex": spec, **locale(collation), **opts}]
                for n, change in enumerate([{}, {"expireAfterSeconds": 10}, {"expireAfterSeconds": "off"},
                                            {"validationAction": "warn"}, {"expireAfterSeconds": 0}]):
                    if change:
                        setup = [{"collMod": name, **change}]
                    cases = [
                        (f"{name}-{n}-collection", {"listCollections": 1, "filter": {"name": name}}, []),
                        (f"{name}-{n}-index", {"listIndexes": name}, []),
                    ]
                    yield setup, cases


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, commands())
            for setup, cases in catalogs():
                rows += capture_pipeline(address, client, DB, setup, cases)
            return normalize_collection_uuids(rows)
        finally:
            conn.drop_database(DB)


def clustered_collections_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
