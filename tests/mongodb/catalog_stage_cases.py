"""$listClusterCatalog database and admin sources against standalone MongoDB."""
from itertools import product

from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "cluster_catalog_ordinary"
OTHER = "cluster_catalog_peer"
NAME = "$listClusterCatalog"
BASE = {NAME: {}}
OPTIONS = ("tracked", "shards", "balancingConfiguration")
SETUP = [
    {"dropDatabase": 1},
    {"create": "alpha"},
    {"insert": "beta", "documents": [{"_id": 2, "a": 1}]},
    {"createIndexes": "beta", "indexes": [{"name": "a", "key": {"a": 1}}]},
    {"create": "has.dots", "validator": {"a": {"$gte": 0}}, "validationAction": "warn",
     "validationLevel": "moderate"},
    {"create": "café", "validator": {"$jsonSchema": {"bsonType": "object", "required": ["a"]}}},
    {"create": "v", "viewOn": "beta", "pipeline": [{"$project": {"_id": 0, "a": 1}}]},
    {"create": "vv", "viewOn": "v", "pipeline": [{"$match": {"a": {"$gte": 0}}}]},
]
# The driver checks concrete UUIDs against listCollections independently below.
STABLE = [{"$sort": {"ns": 1}}, {"$project": {"info.uuid": 0}}]


def ordinary():
    values = [None, False, True, "", 0, 1.0, Int64(7), Decimal128("0.0"), [], ["db"], Binary(b"x"),
              "ordinary", {"foo": True}, {"sharded": 1}, {"shardKey": True}, {"db": DB}, {"name": "alpha"}]
    for i, value in enumerate(values):
        for j, target in enumerate([1, "alpha", "absent"]):
            for strict in [False, True]:
                yield f"operand-{i}-{j}-{strict}", aggregate(
                    [{NAME: value}], source=target, apiVersion="1", apiStrict=strict), []
    for key in OPTIONS:
        for i, value in enumerate([None, 0, -1, 1.0, Int64(1), Decimal128("1"), "yes", [], {}, Binary(b"b")]):
            yield f"flag-{key}-{i}", aggregate([{NAME: {key: value}}], source=1), []
    for i, flags in enumerate(product([True, False, None], repeat=len(OPTIONS))):
        spec = {k: v for k, v in zip(OPTIONS, flags) if v is not None}
        for batch in [0, 1, 4, 8]:
            yield f"valid-{i}-{batch}", aggregate([{NAME: spec}, *STABLE], batch, 1), []
    for i, start in enumerate([
        [BASE, BASE], [{"$match": {}}, BASE], [{"$documents": [{}]}, BASE],
        [{"$match": {}}, {NAME: []}], [BASE, {"$documents": [1]}],
        [{"$facet": {"x": [BASE]}}], [BASE, {"$facet": {"x": [BASE]}}],
        [{"$documents": [{}]}, {"$facet": {"x": [BASE]}}],
        [{"$lookup": {"from": "beta", "pipeline": [BASE], "as": "m"}}],
        [{"$unionWith": {"coll": "alpha", "pipeline": [BASE]}}],
        [{"$lookup": {"pipeline": [BASE], "as": "m"}}],
        [{"$unionWith": {"pipeline": [BASE]}}],
        [BASE, {"$limit": 0}], [BASE, {"$stageUnknown": 1}],
    ]):
        for target in [1, "alpha"]:
            yield f"placement-{i}-{target}", aggregate(start, 0, target), []
    for i, options in enumerate([
        {"apiVersion": "1"}, {"apiVersion": "1", "apiStrict": True},
        {"apiVersion": "1", "apiDeprecationErrors": True},
        *[{"readConcern": {"level": x}} for x in ["local", "available", "majority", "snapshot", "linearizable"]],
        {"allowDiskUse": True}, {"allowDiskUse": False}, {"maxTimeMS": 0}, {"comment": {"probe": 1}},
        {"hint": "_id_"}, {"hint": {"a": 1}}, {"collation": {"locale": "simple"}},
        {"writeConcern": {"w": 1}}, {"writeConcern": {"w": 2}}, {"bypassDocumentValidation": True},
    ]):
        yield f"envelope-{i}", aggregate([BASE, *STABLE], 2, 1, **options), []
    for i, tail in enumerate([
        [{"$group": {"_id": "$type", "total": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
        [{"$match": {"info.readOnly": True}}, {"$sort": {"ns": 1}}],
        [{"$match": {"idIndex": {"$exists": True}}}, *STABLE],
        [{"$project": {"ns": 1, "kind": {"$type": "$info.uuid"}}}, {"$sort": {"ns": 1}}],
        [{"$facet": {"n": [{"$count": "n"}], "views": [{"$match": {"type": "view"}}, *STABLE]}}],
        [{"$project": {"type": 1, "ns": 1}}, {"$sort": {"ns": -1}}, {"$skip": 2}, {"$limit": 3}],
        [{"$match": {"db": {"$ne": DB}}}],
        [{"$match": {"ns": DB + ".alpha"}}, {"$lookup": {"from": "beta", "pipeline": [], "as": "rows"}},
         *STABLE],
    ]):
        yield f"downstream-{i}", aggregate([BASE, *tail], 1, 1), []
    for batch in [0, 1]:
        yield f"change-{batch}", aggregate([BASE, *STABLE], batch, 1), [{"create": f"late{batch}"}]
    yield "drop", aggregate([BASE, *STABLE], 0, 1), [{"drop": "alpha"}]
    for i, spec in enumerate([
        1, None, False, [], "majority", {}, {"w": 0}, {"w": 1}, {"w": 2}, {"w": "majority"},
        {"w": "unsupported"}, {"w": None}, {"w": -1}, {"w": True}, {"j": True}, {"j": "yes"},
        {"fsync": True}, {"fsync": True, "j": True}, {"wtimeout": "no"}, {"comment": True},
    ]):
        for j, (target, pipeline) in enumerate([
            ("beta", []), ("beta", [{"$count": "n"}]), (1, [{"$documents": [{"a": 1}]}]),
            (1, [BASE, {"$count": "n"}]),
        ]):
            yield f"write-concern-{i}-{j}", aggregate(pipeline, 1, target, writeConcern=spec), []


def capture(address, client):
    rows = capture_pipeline(address, client, DB, SETUP, ordinary())
    other = [{"dropDatabase": 1}, {"create": "alpha"}, {"create": "other"}]
    scoped = [{"$match": {"db": {"$in": [DB, OTHER]}}}, *STABLE]
    rows += capture_pipeline(address, client, OTHER, other, [
        ("peer", aggregate([BASE, *scoped], 2, 1), []),
        ("peer-dropped", aggregate([BASE], 0, 1), [{"dropDatabase": 1}]),
        ("peer-recreated", aggregate([BASE, *STABLE], 0, 1), [{"create": "new"}]),
    ])
    rows += capture_pipeline(address, client, "admin", [], [
        (f"admin-{batch}", aggregate([{NAME: dict.fromkeys(OPTIONS, True)}, *scoped], batch, 1), [])
        for batch in [0, 1, 3, 16]
    ])
    return rows


def catalog_stage_cases(addresses, client):
    checked = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as connection:
            for name in [DB, OTHER]:
                db = connection[name]
                listed = {item.pop("name"): item for item in db.list_collections()}
                rows = list(db.aggregate([BASE], batchSize=1))
                assert len(listed) == len(rows)
                for row in rows:
                    assert row["db"] == name and row["sharded"] is False
                    collection = row["ns"].split(".", 1)[1]
                    assert row == {"ns": name + "." + collection, "db": name, **listed.pop(collection),
                                   "sharded": False}
                assert not listed
                db.command({"dropDatabase": 1})
    return checked + 2
