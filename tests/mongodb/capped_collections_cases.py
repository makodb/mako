"""Capped collection options, insertion-order scans, trimming and index maintenance."""
from bson import Decimal128, Int64
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from replica_commands_cases import STRICT

DB = "capped_collection_tests"
CREATE = {"create": "c", "capped": True, "size": 700}
VALUES = [None, False, True, "x", {}, [], -3, 0, 1, 2.7, -0.1, 0.6, Int64(9),
          Int64(2**31 - 1), Int64(2**31), Int64(2**50), Int64(2**50 + 1),
          Decimal128("0.7"), Decimal128("3.5")]
ORDER = [51, -18, 78, 1, 92, 77, -22, 16]
DOCS = [{"_id": value, "key": i, "x": "a" * (i + 2)} for i, value in enumerate(ORDER)]


def catalog():
    for key in ["capped", "size", "max", "autoIndexId"]:
        for i, value in enumerate(VALUES):
            for j, options in enumerate([{}, {"capped": True}, CREATE, {**CREATE, **STRICT}]):
                yield f"create-{key}-{i}-{j}", [{"drop": "c"}], {"create": "c", **options, key: value}
    for capped in [False, True]:
        for key in ["cappedSize", "cappedMax"]:
            for i, value in enumerate(VALUES):
                for j, options in enumerate([{}, STRICT, {"dryRun": True}, {"validator": {"k": 1}}]):
                    yield f"change-{capped}-{key}-{i}-{j}", [
                        {"drop": "c"}, CREATE if capped else {"create": "c"},
                    ], {"collMod": "c", key: value, **options}
    for key in ["cappedSize", "cappedMax"]:
        yield f"absent-{key}", [{"drop": "c"}], {"collMod": "c", key: 1}
    for i, fields in enumerate([{}, {"max": 3}, {"validator": {"a": 1}}, {"autoIndexId": True}]):
        command = {**CREATE, **fields}
        yield f"same-{i}", [{"drop": "c"}, command], command.copy()


def readers(prefix):
    for i, opts in enumerate([{}, {"sort": {"$natural": 1}}, {"sort": {"$natural": -1}},
                              {"sort": {"_id": 1}}, {"hint": {"$natural": -1}},
                              {"hint": "_id_"}, {"sort": {"key": 1}, "hint": "key_1"},
                              {"filter": {"_id": {"$gte": 2}}, "sort": {"_id": -1}},
                              {"filter": {"_id": {"$in": ORDER}}, "sort": {"_id": 1}}]):
        yield f"{prefix}-find-{i}", {"find": "c", "batchSize": 2, **opts}, []
    for i, stages in enumerate([
        [], [{"$sort": {"_id": 1}}], [{"$group": {"_id": None, "ids": {"$push": "$_id"}}}],
        [{"$collStats": {"storageStats": {}}}, {"$project": {
            "_id": 0, "cap": "$storageStats.capped", "size": "$storageStats.size",
            "max": "$storageStats.max", "capSize": "$storageStats.maxSize", "n": "$storageStats.count"}}],
    ]):
        yield f"{prefix}-aggregate-{i}", aggregate(stages, batch=2, source="c"), []


def populated(address, client):
    for i, opts in enumerate([{"size": 1}, {"size": 128}, {"size": 257}, {"size": 500, "max": 3},
                              {"size": 141, "max": 5}, {"max": 0}, {"max": -1}, {"max": 8}]):
        setup = [{"drop": "c"}, {**CREATE, **opts},
                 {"createIndexes": "c", "indexes": [{"key": {"key": 1}, "name": "key_1", "unique": True}]},
                 {"insert": "c", "documents": DOCS}]
        yield from capture_pipeline(address, client, DB, setup, readers(f"start-{i}"))
        for j, changes in enumerate([
            [{"collMod": "c", "cappedMax": 2, "cappedSize": 128}],
            [{"insert": "c", "documents": [{"_id": 2, "key": 100}]}],
            [{"update": "c", "updates": [{"q": {"_id": 2}, "u": {"$set": {"x": "v" * 148}}}]}],
            [{"insert": "c", "documents": [{"_id": 0, "key": 101}]}],
            [{"collMod": "c", "cappedMax": 4, "cappedSize": 500},
             {"insert": "c", "documents": DOCS[:4]}],
            [{"delete": "c", "deletes": [{"q": {"_id": ORDER[2]}, "limit": 1}]},
             {"insert": "c", "documents": [DOCS[2]]}],
            [{"findAndModify": "c", "query": {"_id": ORDER[0]}, "update": {"$set": {"key": 502}}}],
            [{"findAndModify": "c", "query": {"_id": ORDER[1]}, "remove": True},
             {"insert": "c", "documents": [DOCS[1]]}],
        ]):
            yield from capture_pipeline(address, client, DB, changes, readers(f"writes-{i}-{j}"))


def modifications():
    initial = [{"drop": "c"}, {**CREATE, "max": 2},
               {"createIndexes": "c", "indexes": [{"key": {"key": 1}, "name": "key_1", "unique": True}]},
               {"insert": "c", "documents": DOCS[:2]}]
    for i, doc in enumerate([DOCS[0], {"_id": 110, "key": 0}, DOCS[2], DOCS[0]]):
        yield f"duplicate-{i}", initial if i == 0 else [], {"insert": "c", "documents": [doc]}
        yield f"count-{i}", [], {"count": "c"}
        yield f"lookup-{i}", [], {"distinct": "c", "key": "key"}
    for i, value in enumerate([4, -2, 3, 1, 0, 2]):
        yield f"upsert-{i}", [], {"update": "c", "updates": [
            {"q": {"_id": value}, "u": {"$set": {"key": value + 30}}, "upsert": True}]}
        yield f"upsert-ids-{i}", [], {"distinct": "c", "key": "_id"}
    yield "truncate", [], {"delete": "c", "deletes": [{"q": {}, "limit": 0}]}
    yield "empty", [], {"count": "c"}
    yield "reset", [], {"insert": "c", "documents": DOCS}
    yield "reset-count", [], {"count": "c"}


def pipelines(address, client):
    setup = [{"drop": "c"}, {**CREATE, "max": 3}, {"drop": "src"},
             {"insert": "src", "documents": [{"_id": i, "key": i} for i in range(12)]},
             {"insert": "c", "documents": DOCS[:2]}]
    for i, stage in enumerate([{"$out": "c"}, {"$merge": "c"}]):
        operation = aggregate([{"$sort": {"_id": 1}}, stage], source="src")
        yield from capture_pipeline(address, client, DB, setup if i == 0 else [],
                                    [(f"target-{i}", operation, []),
                                     (f"read-target-{i}", {"find": "c", "batchSize": 1}, [])])


def metadata(conn):
    db = conn[DB]
    result = []
    try:
        db.command({**CREATE, "max": 4, "validator": {"key": {"$type": "int"}}})
        db.c.create_index("key", unique=True)
        db.c.insert_many(DOCS)
        for change in [{}, {"cappedSize": 6}, {"cappedMax": 1}, {"cappedSize": 4096, "cappedMax": 0}]:
            if change:
                db.command({"collMod": "c", **change})
            result.append(db.c.options())
            for scale in [1, 3]:
                stats = db.command("collStats", "c", scale=scale)
                result.append({key: stats[key] for key in ["size", "count", "capped", "max", "maxSize", "nindexes"]})
            db.c.insert_one({"_id": len(result), "key": 100 + len(result)})
            assert db.command("validate", "c", full=True)["valid"]
        result.append(db.command("dbHash")["capped"])
        result.append(list(db.c.find().sort("$natural", 1)))
        return result
    finally:
        conn.drop_database(DB)


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, catalog())
            rows.extend(capture_commands(address, client, DB, modifications()))
            rows.extend(populated(address, client))
            rows.extend(pipelines(address, client))
            return rows
        finally:
            conn.drop_database(DB)


def capped_collections_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    results = []
    for address in addresses:
        with client(address) as conn:
            results.append(metadata(conn))
    assert results[0] == results[1], results
    return count + 1
