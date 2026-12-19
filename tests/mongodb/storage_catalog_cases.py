"""Storage catalog metadata, error precedence, permissions and cursor lifetime."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from clustered_collections_cases import NAMED, STRICT
from collation_indexes_cases import WEAK

DB = "storage_catalog"
STAGE = {"$listCatalog": {}}
STABLE = [
    {"$project": {"md.options.uuid": 0, "ident": 0, "idxIdent": 0}},
    {"$sort": {"ns": 1}},
]
TYPES = {"$project": {"_id": 0, "uuid": {"$type": "$md.options.uuid"}, "ident": {"$type": "$ident"},
                      "idx": {"$map": {"input": {"$objectToArray": "$idxIdent"},
                                       "as": "pair", "in": ["$$pair.k", {"$type": "$$pair.v"}]}}}}
SETUP = [
    {"dropDatabase": 1},
    {"create": "simple"}, {"create": "cluster", "clusteredIndex": NAMED, "expireAfterSeconds": 24},
    {"create": "weak", "validator": {"n": {"$gte": 0}}, "collation": WEAK, "validationLevel": "moderate"},
    {"create": "limited", "capped": True, "size": 16384, "max": 15},
    {"create": "alias", "viewOn": "simple"},
    {"create": "filtered", "viewOn": "simple", "pipeline": [{"$match": {"n": 1}}]},
    {"create": "translated", "viewOn": "weak", "collation": WEAK},
]
INDEXES = [
    {"name": "dotted", "key": {"a.b": 1, "n": -1}},
    {"name": "hashed", "key": {"n": "hashed"}},
    {"name": "any", "key": {"$**": 1}},
    {"name": "search", "key": {"s": "text"}},
    {"name": "flat", "key": {"geo": "2d"}},
    {"name": "spherical", "key": {"geo": "2dsphere"}},
    {"name": "hidden", "key": {"t": 1}, "expireAfterSeconds": 20, "hidden": True},
]
ROWS = [{"_id": 3, "n": 1, "a": [{"b": [3, 4]}, {"b": 1}], "s": "abc"}]


def catalog(name, batch=101, **opts):
    return aggregate([STAGE, *STABLE], batch, name, **opts)


def local():
    for i, name in enumerate(["simple", "missing", "limited", "weak", "cluster", "alias", "filtered",
                              "translated", "system.views", 1]):
        for j, spec in enumerate([{}, None, [], 1, True, "x", {"db": DB}, {"ns": "x"}]):
            for k, opts in enumerate([{}, STRICT]):
                stages = [{"$listCatalog": spec}, *STABLE]
                yield f"options-{i}-{j}-{k}", aggregate(stages, 1, name, **opts), []
        for j, stages in enumerate([[STAGE, STAGE], [{"$match": {}}, STAGE], [{"$documents": []}, STAGE],
                                    [{"$facet": {"f": [STAGE]}}], [STAGE, {"$count": "n"}]]):
            yield f"placement-{i}-{j}", aggregate(stages, 1, name), []
        for j, read in enumerate(["local", "available", "majority", "linearizable", "snapshot"]):
            yield f"concern-{i}-{j}", catalog(name, readConcern={"level": read}), []
        if name != 1:
            for size in [0, 1, 10]:
                yield f"empty-{i}-{size}", catalog(name, size), []
    for name in ["simple", "cluster"]:
        for i, changes in enumerate([
            [{"createIndexes": name, "indexes": INDEXES}], [{"insert": name, "documents": ROWS}],
            [{"delete": name, "deletes": [{"q": {}, "limit": 0}]}], [{"reIndex": name}],
            [{"dropIndexes": name, "index": "*"}],
        ]):
            yield f"change-{name}-{i}", catalog(name, 0), changes
            yield f"after-{name}-{i}", catalog(name), []
            yield f"identifiers-{name}-{i}", aggregate([STAGE, TYPES], 1, name), []
    for i, changes in enumerate([[{"create": "created"}], [{"drop": "created"}],
                                 [{"create": "created", "clusteredIndex": NAMED}]]):
        yield f"defer-{i}", catalog("created", 0), changes


def capture(address, client):
    with client(address) as conn:
        try:
            records = capture_pipeline(address, client, DB, SETUP, local())
            scoped = [STAGE, {"$match": {"db": DB}}, *STABLE]
            records += capture_pipeline(address, client, "admin", [], [
                (f"global-{n}", aggregate(scoped, n, 1), []) for n in [0, 1, 2, 64]
            ])
            return records
        finally:
            conn.drop_database(DB)


def storage_catalog_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
