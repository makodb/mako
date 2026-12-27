"""Clustered keys, secondary indexes, expiration options and catalog accounting."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from clustered_collections_cases import CLUSTER, KEY, NAMED, STRICT
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale
from validate_cases import normalize

DB = "clustered_indexes"
IX = {"key": {"k": 1}, "name": "k"}
DOCS = [{"_id": key, "n": i, "k": i % 2} for i, key in enumerate([3, None, 2, "ABC", "a", False, 1, -3])]


def commands(name, spec):
    add = {"createIndexes": name}
    positions = [{"name": n} for n in ["_id_", "tenant", "missing"]] + [{"keyPattern": KEY}]
    for i, pos in enumerate(positions):
        for j, changes in enumerate([{"hidden": True}, {"hidden": False}, {"expireAfterSeconds": 1},
                                     {"unique": True}, {"prepareUnique": True}, {"forceNonUnique": True}]):
            yield f"modify-{name}-{i}-{j}", [], {"collMod": name, "index": {**pos, **changes}}
    for i, opts in enumerate([{}, {"unique": True}, {"hidden": True}, {"sparse": True}, {"v": 1},
                              {"expireAfterSeconds": 2}, {"collation": SIMPLE}, {"collation": WEAK},
                              {"clustered": True}, {"clustered": False}, {"partialFilterExpression": {"k": 1}}]):
        for label in ["tenant", "_id_", "other"]:
            idx = {"key": KEY, "name": label, **opts}
            yield f"same-{name}-{i}-{label}", [], {**add, "indexes": [idx]}
    for i, opts in enumerate([{}, {"unique": True}, {"hidden": True}, {"v": 1}, {"sparse": True},
                              {"expireAfterSeconds": 2}, {"collation": SIMPLE}, {"collation": WEAK},
                              {"clustered": True}, {"clustered": False}, {"partialFilterExpression": {"k": 1}}]):
        idx = {"key": {"x": 1}, "name": spec.get("name", "_id_"), **opts}
        yield f"conflict-{name}-{i}", [], {**add, "indexes": [idx]}
    for i, extra in enumerate([{}, {"unique": False}, {"unique": 1}, {"unique": True, "hidden": True},
                               {"unique": True, "expireAfterSeconds": 5}, {"unique": True, "collation": SIMPLE},
                               {"unique": True, "v": 1}, {"unique": True, "ns": "x"}]):
        for j, key in enumerate([KEY, {"m": 1}]):
            idx = {"key": key, "name": "explicit", "clustered": True, "unique": True, **extra}
            yield f"explicit-{name}-{i}-{j}", [], {**add, "indexes": [idx]}
    for i, indexes in enumerate([[IX], [IX], [IX, {"key": KEY, "name": "x"}],
                                [{"key": {"_id": -1}, "name": "rev"}],
                                [{"key": {"_id": 1, "k": -1}, "name": "multi"}],
                                [{"key": {"n": -1}, "name": "n", "unique": True}]]):
        yield f"build-{name}-{i}", [], {**add, "indexes": indexes}
    for i, opts in enumerate([{}, {"metadata": True}, {"full": True}, STRICT]):
        yield f"validate-{name}-{i}", [], {"validate": name, **opts}
    yield f"reindex-{name}", [], {"reIndex": name}
    primary = spec.get("name", "_id_")
    for i, index in enumerate([primary, KEY, {"_id": -1}, "_id_", [primary], [primary, "k"],
                               ["k", primary], ["k", "unknown"], "n", {"k": 1}, "*", "*"]):
        yield f"drop-{name}-{i}", [], {"dropIndexes": name, "index": index}
    yield f"empty-reindex-{name}", [], {"reIndex": name}
    yield f"empty-validate-{name}", [], {"validate": name}


def listings(name, prefix):
    yield f"{prefix}-{name}-indexes", {"listIndexes": name, "cursor": {"batchSize": 1}}, []
    yield f"{prefix}-{name}-stats", {"aggregate": name, "cursor": {}, "pipeline": [
        {"$indexStats": {}}, {"$project": {"key": 1, "name": 1, "spec": 1}},
        {"$sort": {"name": 1}},
    ]}, []
    yield f"{prefix}-{name}-catalog", {"aggregate": name, "cursor": {}, "pipeline": [
        {"$listCatalog": {}}, {"$project": {"_id": 0, "md.ns": 1, "md.options.clusteredIndex": 1,
                                          "md.options.expireAfterSeconds": 1, "md.indexes.spec": 1}},
    ]}, []
    yield f"{prefix}-{name}-count", {"aggregate": name, "cursor": {}, "pipeline": [
        {"$collStats": {"storageStats": {}}},
        {"$project": {"_id": 0, "count": "$storageStats.count", "n": "$storageStats.nindexes",
                      "names": {"$map": {"input": {"$objectToArray": "$storageStats.indexSizes"},
                                         "as": "index", "in": "$$index.k"}}}},
    ]}, []


def declarations():
    for i, opts in enumerate([{}, {"clusteredIndex": NAMED}]):
        name = f"origin_{i}"
        yield f"declare-{i}", [], {"create": name, **opts}
        for j, flag in enumerate([False, 0, None, "ok", [], {}, 1, -1, True]):
            for k, key in enumerate([KEY, {"x": 1}]):
                idx = {"key": key, "name": "explicit", "clustered": flag, "unique": True}
                for target in [name, "missing"]:
                    yield f"declare-{i}-{j}-{k}-{target}", [], {"createIndexes": target, "indexes": [idx]}
        yield f"drop-origin-{i}", [], {"drop": name}
    yield "limit-create", [], {"create": "many", "clusteredIndex": NAMED}
    indexes = [{"key": {f"f{i}": 1}, "name": f"ix{i}"} for i in range(64)]
    yield "max-indexes", [], {"createIndexes": "many", "indexes": indexes}
    yield "extra-index", [], {"createIndexes": "many", "indexes": [IX]}
    yield "clear-limit", [], {"dropIndexes": "many", "index": "*"}
    yield "drop-limit", [], {"drop": "many"}


def normalize_validate(db, command, reply):
    if "validate" in command:
        normalize(db, command, reply)


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, spec in enumerate([CLUSTER, NAMED]):
                for j, loc in enumerate([None, WEAK]):
                    for k, opts in enumerate([{}, {"expireAfterSeconds": 100}]):
                        name = f"c{i}{j}{k}"
                        setup = [{"create": name, "clusteredIndex": spec, **locale(loc), **opts},
                                 {"insert": name, "documents": DOCS}]
                        records += capture_pipeline(address, client, DB, setup, listings(name, "new"))
                        records += capture_commands(address, client, DB, commands(name, spec), normalize_validate)
                        records += capture_pipeline(address, client, DB, [], listings(name, "dropped"))
                        indexes = [IX, {"key": {"n": 1}, "name": "n", "hidden": True}]
                        setup = [{"createIndexes": name, "indexes": indexes}]
                        records += capture_pipeline(address, client, DB, setup, listings(name, "built"))
            records += capture_commands(address, client, DB, declarations())
            return records
        finally:
            conn.drop_database(DB)


def clustered_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
