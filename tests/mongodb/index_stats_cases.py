"""Reference $indexStats parser, cursor, catalog and per-operation snapshots."""
from datetime import datetime

from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "index_stats_probe"
BASE = {"$indexStats": {}}
ROWS = [{"_id": 1, "x": 1, "a": "a"}, {"_id": 2, "x": 2, "a": "b"}, {"_id": 3, "x": 2}]
INDEXES = [
    {"key": {"x": 1}, "name": "x"},
    {"key": {"a": 1}, "name": "optional", "sparse": True},
    {"key": {"x": -1, "a": 1}, "name": "hidden", "hidden": True},
    {"key": {"k": 1}, "name": "filtered", "partialFilterExpression": {"k": {"$gt": 0}}},
    {"key": {"b": "hashed"}, "name": "hashed"},
]
SETUP = [
    {"dropDatabase": 1},
    {"create": "empty"},
    {"insert": "c", "documents": ROWS},
    {"createIndexes": "c", "indexes": INDEXES},
    {"create": "v", "viewOn": "c", "pipeline": [{"$match": {"x": 2}}]},
    {"create": "alias", "viewOn": "c", "pipeline": []},
    {"create": "nested", "viewOn": "alias", "pipeline": []},
]
SORT = {"$sort": {"name": 1}}
STABLE = [SORT, {"$set": {"host": {"$type": "$host"}, "accesses.since": {"$type": "$accesses.since"}}}]
TOTALS = [SORT, {"$project": {"name": 1, "ops": "$accesses.ops"}}]


def cases():
    for i, value in enumerate([None, True, 1, 1.5, Int64(5), Decimal128("0"), [], [1], "no", Binary(b"b"),
                               {"a": 1}, {"name": "x"}, {"allHosts": True}, {}]):
        for j, target in enumerate([1, "c", "missing", "v"]):
            for strict in [False, True]:
                yield f"operand-{i}-{j}-{strict}", aggregate(
                    [{"$indexStats": value}, *STABLE], 1, target, apiVersion="1", apiStrict=strict), []
    for i, target in enumerate(["c", "alias", "nested", "v", "system.views", "missing", "empty", "bad.name",
                                "a\x00b", "a$b", "x" * 260, "", ".bad"]):
        for batch in [0, 1, 3, 6, 100]:
            yield f"source-{i}-{batch}", aggregate([BASE, *STABLE], batch, target), []
    for i, tail in enumerate([
        [{"$count": "n"}], [{"$match": {"spec.hidden": True}}, *STABLE],
        [{"$match": {"spec.sparse": True}}, *STABLE], [{"$match": {"name": "_id_"}}, *STABLE],
        [{"$match": {"accesses.ops": {"$gt": 0}}}, *STABLE], [SORT, {"$skip": 1}, {"$limit": 2}, *STABLE],
        [{"$group": {"_id": None, "ops": {"$sum": "$accesses.ops"}, "count": {"$sum": 1}}}],
        [{"$facet": {"total": [{"$count": "n"}], "indexes": TOTALS}}],
        [{"$project": {"name": 1, "key": 1, "ops": {"$type": "$accesses.ops"},
                       "date": {"$type": "$accesses.since"}, "node": {"$type": "$host"}}}, SORT],
    ]):
        yield f"pipeline-{i}", aggregate([BASE, *tail], 1, "c"), []
    for i, options in enumerate([
        {"readConcern": {"level": level}} for level in ("local", "majority", "available", "snapshot", "linearizable")
    ] + [{"apiVersion": "1", "apiDeprecationErrors": True}, {"comment": {"probe": 1}},
         {"hint": "_id_"}, {"hint": "unknown"}, {"allowDiskUse": False}, {"writeConcern": {"w": 1}}]):
        yield f"envelope-{i}", aggregate([BASE, *STABLE], 2, "c", **options), []
    for i, pipeline in enumerate([
        [BASE, BASE], [{"$match": {}}, BASE], [{"$documents": [{}]}, BASE], [BASE, {"$indexStats": 1}],
        [{"$match": {}}, {"$indexStats": 1}], [{"$facet": {"a": [BASE]}}],
        [{"$facet": {"a": [{"$indexStats": []}]}}], [BASE, {"$facet": {"a": [BASE]}}],
        [{"$listClusterCatalog": {}}, BASE], [BASE, {"$documents": []}],
    ]):
        for target in [1, "c"]:
            yield f"placement-{i}-{target}", aggregate(pipeline, 0, target), []
    for i, action in enumerate(actions()):
        yield f"usage-{i}-{next(iter(action))}", aggregate([BASE, *TOTALS], 0, "c"), [action]
    yield "stable", aggregate([BASE, *TOTALS], 1, "c"), [
        {"find": "c", "filter": {"x": 2}}, {"dropIndexes": "c", "index": "hidden"}]
    yield "changed", aggregate([BASE, *STABLE], 1, "c"), []
    for hidden in [True, False]:
        yield f"collmod-{hidden}", aggregate([BASE, *STABLE], 0, "c"), [
            {"collMod": "c", "index": {"name": "x", "hidden": hidden}}]
    yield "rebuilt", aggregate([BASE, *STABLE], 0, "c"), [
        {"find": "c", "hint": "x"}, {"dropIndexes": "c", "index": "x"},
        {"createIndexes": "c", "indexes": [INDEXES[0]]}]
    yield "late", aggregate([BASE, *STABLE], 0, "late"), [{"create": "late"}]
    yield "empty-index", aggregate([BASE, *STABLE], 0, "late"), [
        {"createIndexes": "late", "indexes": [INDEXES[0]]}, {"find": "late", "hint": "x"}]
    yield "now-populated", aggregate([BASE, *STABLE], 0, "late"), [
        {"insert": "late", "documents": ROWS}, {"find": "late", "filter": {"x": 2}}]
    yield "recreated", aggregate([BASE, *STABLE], 0, "c"), [{"drop": "c"}, {"create": "c"}]


def actions():
    yield {"insert": "c", "documents": [{"_id": 4, "x": 4}]}
    for query in [{}, {"_id": 1}, {"_id": 700}, {"x": 2}, {"a": "a"}, {"_id": {"$gt": 1}}]:
        yield {"find": "c", "filter": query}
    for hint in ["x", "_id_", {"x": 1}, {"$natural": 1}, "optional"]:
        yield {"find": "c", "hint": hint}
    yield {"find": "c", "filter": {"x": 2}, "hint": {"$natural": 1}}
    yield {"find": "c", "sort": {"_id": 1}}
    yield {"find": "c", "sort": {"x": 1}}
    yield {"explain": {"find": "c", "filter": {"x": 2}, "hint": "x"}, "verbosity": "executionStats"}
    yield {"validate": "c"}
    yield {"listIndexes": "c"}
    yield {"count": "c"}
    yield {"count": "c", "query": {"_id": 2}}
    yield {"count": "c", "query": {"x": 2}}
    yield {"count": "c", "hint": "x"}
    for field in ["x", "a", "_id", "unindexed"]:
        yield {"distinct": "c", "key": field}
    for field in ["x", "_id"]:
        yield aggregate([{"$match": {field: 2}}], source="c")
        yield aggregate([{"$match": {field: 2}}, {"$count": "n"}], source="c")
        yield aggregate([], source="c", hint="x" if field == "x" else "_id_")
    for field in ["x", "_id"]:
        yield {"update": "c", "updates": [{"q": {field: n}, "u": {"$inc": {"i": 1}}, "multi": True}
                                           for n in [1, 2, 100]]}
        yield {"findAndModify": "c", "query": {field: 1}, "update": {"$inc": {"i": 1}}}
        yield {"delete": "c", "deletes": [{"q": {field: 700}, "limit": 1}]}
    yield {"delete": "c", "deletes": [{"q": {"_id": 4}, "limit": 1}]}


def capture(address, client):
    return capture_pipeline(address, client, DB, SETUP, cases())


def index_stats_cases(addresses, client):
    checked = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as conn:
            db = conn[DB]
            c = db.c
            c.insert_many([dict(row) for row in ROWS])
            c.create_index("x", name="x")
            def stats(source):
                indexes = {item["name"]: item for item in source.list_indexes()}
                found = {}
                for row in source.aggregate([BASE], batchSize=1):
                    assert row["host"] and isinstance(row["host"], str)
                    assert row["spec"] == indexes.pop(row["name"])
                    assert row["key"] == row["spec"]["key"]
                    assert isinstance(row["accesses"]["since"], datetime)
                    assert isinstance(row["accesses"]["ops"], Int64)
                    found[row["name"]] = row["accesses"]
                assert not indexes
                return found

            before = stats(c)
            cursor = c.find({}, hint="x", batch_size=1)
            next(cursor)
            during = stats(c)
            assert list(cursor)
            assert stats(c) == during
            assert before["x"]["ops"] == 0 and during["x"]["ops"] == 1
            assert before["x"]["since"] == during["x"]["since"]
            c.rename("renamed")
            assert stats(db.renamed) == during
            db.command({"dropDatabase": 1})
    return checked + 3
