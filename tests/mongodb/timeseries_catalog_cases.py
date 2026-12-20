"""Time-series creation, logical definitions, physical storage and index catalogs."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline, normalize_collection_uuids
from clustered_collections_cases import CLUSTER, STRICT
from collation_indexes_cases import SIMPLE, WEAK

DB = "timeseries_catalog"
TIME = {"timeField": "at"}
META = {**TIME, "metaField": "site"}
SPAN = "bucketMaxSpanSeconds"
ROUND = "bucketRoundingSeconds"
BUCKET = "system.buckets."


def specifications():
    yield from (None, True, 0, 1, "", [], {}, {"foo": 1}, {"metaField": "tag"}, {**META, "field": "x"})
    for field in ("timeField", "metaField", "granularity", SPAN, ROUND):
        for value in (None, False, True, 0, -1, 0.2, {}, [1], "", "a.b", "_id", "at", "$tag", "SECONDS",
                      "seconds", "minutes", "hours", "days", Int64(60), 600.5, Decimal128("20"), 31536001):
            yield {**TIME, field: value}
    for value in (1, 35.9, 3600, 86400, Int64(30), Decimal128("30.6"), 31536000, 31536001, 2**40,
                  float("inf"), float("nan")):
        yield {**META, ROUND: value, SPAN: value}
    for granularity in ["seconds", "minutes", "hours"]:
        for extra in [{SPAN: 3600}, {SPAN: 86400}, {SPAN: 2592000}, {ROUND: 60}, {SPAN: 1, ROUND: 1}]:
            yield {**META, "granularity": granularity, **extra}
    yield {**META, SPAN: 20, ROUND: 10}


def combinations():
    yield from [
        {"capped": True}, {"capped": False}, {"capped": True, "size": 1024}, {"size": 1}, {"max": 10},
        {"viewOn": "base"}, {"pipeline": []}, {"viewOn": "base", "pipeline": []}, {"validator": {}},
        {"validationLevel": "off"}, {"validationAction": "warn"}, {"idIndex": {}}, {"autoIndexId": False},
        {"autoIndexId": True}, {"temp": True}, {"recordIdsReplicated": True}, {"storageEngine": {}},
        {"indexOptionDefaults": {}}, {"changeStreamPreAndPostImages": {"enabled": True}},
    ]
    for value in [False, True, CLUSTER, {}, 0, "bad", None]:
        yield {"clusteredIndex": value}
    for value in [None, "off", {}, [], True, -1, -0.1, 0, 10.5, Decimal128("15.4"), Int64(120), float("nan")]:
        yield {"expireAfterSeconds": value}


def commands():
    for i, ts in enumerate(specifications()):
        for j, api in enumerate([{}, STRICT]):
            name = f"spec_{i}_{j}"
            yield name, [], {"create": name, "timeseries": ts, **api}
    for i, options in enumerate(combinations()):
        for j, api in enumerate([{}, STRICT]):
            name = f"extra_{i}_{j}"
            yield name, [], {"create": name, "timeseries": META, **options, **api}
    for i, before in enumerate([{}, {"viewOn": "base"}, {"timeseries": TIME}, {"timeseries": META}]):
        name = f"conflict{i}"
        yield name, [], {"create": name, **before}
        for j, other in enumerate([TIME, META, {**META, "granularity": "minutes"}]):
            yield f"{name}-{j}", [], {"create": name, "timeseries": other}
        if "timeseries" in before:
            yield f"{name}-regular", [], {"create": name}
    yield "reserved", [], {"create": BUCKET + "reserved"}
    yield "system", [], {"create": "system.test", "timeseries": TIME}


def definitions(db, name, prefix, api=None):
    api = api or {}
    for target in [name, BUCKET + name]:
        for j, options in enumerate([{}, {"nameOnly": True}, {"cursor": {"batchSize": 0}}]):
            yield f"{prefix}-{target}-catalog-{j}", {
                "listCollections": 1, "filter": {"name": target}, **options, **api}, []
        for j, options in enumerate([{}, {"includeIndexBuildInfo": True}, {"cursor": {"batchSize": 0}}]):
            yield f"{prefix}-{target}-indexes-{j}", {"listIndexes": target, **options, **api}, []
    yield f"{prefix}-view", {"find": "system.views", "filter": {"_id": f"{db}.{name}"}, **api}, []


def catalog_specs():
    for ts in [TIME, META, {**META, "granularity": "minutes"}, {**TIME, "granularity": "hours"},
               {**META, SPAN: 800, ROUND: 800}, {"timeField": "time", "metaField": "devices"}]:
        for opts in [{}, {"expireAfterSeconds": 86400}, {"collation": SIMPLE},
                     {"expireAfterSeconds": Int64(3600), "collation": WEAK}]:
            yield {"timeseries": ts, **opts}


def catalog(address, client):
    records = []
    for i, opts in enumerate(catalog_specs()):
        name = f"catalog.{i}"
        create = {"create": name, **opts}
        for j, api in enumerate([{}, STRICT]):
            prefix = f"ddl-{i}-{j}"
            records += capture_commands(address, client, DB, [
                (prefix + "-create", [], {**create, **api}),
                (prefix + "-repeat", [], {**create, **api}),
            ])
            records += capture_pipeline(address, client, DB, [], definitions(DB, name, prefix, api))
            records += capture_commands(address, client, DB, [
                (prefix + "-drop", [], {"drop": BUCKET + name if j else name, **api}),
                (prefix + "-again", [], {"drop": name, **api}),
            ])
            records += capture_pipeline(address, client, DB, [], [
                (prefix + "-removed", {"listCollections": 1, "filter": {"name": {"$in": [name, BUCKET + name]}}}, []),
            ])
    for i, ts in enumerate([TIME, META]):
        name = f"orphan{i}"
        records += capture_pipeline(address, client, DB, [{"create": BUCKET + name, "timeseries": ts}],
                                    definitions(DB, name, name))
        records += capture_commands(address, client, DB, [(name + "-drop", [], {"drop": BUCKET + name})])
    return records


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, commands())
            return normalize_collection_uuids(rows + catalog(address, client))
        finally:
            conn.drop_database(DB)


def timeseries_catalog_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
