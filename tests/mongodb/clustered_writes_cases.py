"""Clustered writes with real duplicate diagnostics and ordered secondary keys."""
from bson import Decimal128, Int64
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from clustered_collections_cases import CLUSTER, NAMED, KEY
from clustered_reads_cases import DOCS, INDEX, META
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale
from validate_cases import normalize

DB = "clustered_writes"
UNIQUE = {"name": "serial", "key": {"n": 1}, "unique": True}
MULTI = {"name": "multi", "key": {"x": -1}}


def inputs(name):
    for i, value in enumerate([9, 9.0, Decimal128("9.0"), Int64(8), "a", "A", "á", "É", "e",
                               "ZULU", "zulu", "Zulu", {"cat": 1.0}, None, False, "x\x00y", "ß", "ss"]):
        command = {"insert": name, "documents": [{"_id": value, "n": 100 + i}, {"_id": value, "n": 200 + i}],
                   "ordered": False}
        yield f"duplicate-{name}-{i}", [], command
    yield f"clean-{name}", [], {"delete": name, "deletes": [{"q": {"n": {"$gte": 100}}, "limit": 0}]}
    yield f"secondary-{name}", [], {"insert": name, "documents": [{"_id": 11, "n": 1}]}
    yield f"after-{name}", [], {"count": name}
    yield f"remove-key-{name}", [], {"dropIndexes": name, "index": "serial"}


def actions(name, i, hint, j, loc):
    prefix = f"{name}-{i}-{j}"
    opts = {**({"hint": hint} if hint else {}), **locale(loc)}
    for k, q in enumerate([{}, {"k": 1}, {"_id": 6}, {"_id": "A"}, {"_id": {"$in": ["e", "Zulu"]}},
                           {"_id": {"$gt": 2, "$lte": 8}}, {"x": 1}]):
        tag = f"{prefix}-{k}"
        args = {"q": q, **opts}
        yield f"count-{tag}", [], {"count": name, "query": q, **opts}
        yield f"distinct-{tag}", [], {"distinct": name, "query": q, "key": "k", **opts}
        yield f"update-{tag}", [], {"update": name, "updates": [{**args, "u": {"$inc": {"hits": 1}}, "multi": True}]}
        yield f"modify-{tag}", [], {"findAndModify": name, "query": q, "update": {"$set": {"mark": k}},
                                    "fields": {"_id": 1, "hits": 1}, **opts}
        yield f"sorted-{tag}", [], {"findAndModify": name, "query": q, "sort": {"_id": -1},
                                    "update": [{"$set": {"chosen": k}}], "new": True, "fields": {"_id": 1}, **opts}
    yield f"delete-{prefix}", [], {"delete": name, "deletes": [{"q": {"k": 1}, "limit": 1, **opts}]}
    yield f"multi-{prefix}", [], {"delete": name, "deletes": [{"q": {"x": 0}, "limit": 0, **opts}]}
    yield f"upsert-{prefix}", [], {"update": name, "updates": [{"q": {"_id": "A"}, "upsert": True,
                                      "u": {"$set": {"x": [2, 1]}}, **opts}]}
    yield f"modify-upsert-{prefix}", [], {"findAndModify": name, "query": {"_id": "extra"},
                                          "update": {"$set": {"k": 3}}, "upsert": True, "new": True, **opts}
    yield f"check-{prefix}", [], {"validate": name}


def ordered(name, default):
    loc = SIMPLE if default else WEAK
    for i, hint in enumerate([None, KEY, "tenant" if default else "_id_", {"$natural": -1}, "category"]):
        opts = {**({"hint": hint} if hint else {}), "collation": loc}
        for j, q in enumerate([{"_id": {"$gt": 2}}, {"_id": {"$in": [1, 9, 5]}}, {"_id": {"$lt": 6}},
                               {"_id": {"$gte": "A"}}, {"_id": {"$ne": 2}}, {"_id": {"$type": "number"}},
                               {"_id": {"$gte": 3, "$ne": 9}}, {"_id": {"$gt": 2}, "k": 1},
                               {"_id": {"$in": [1, 9, "b"]}}, {"_id": {"$in": [1, 9, None]}},
                               {"$expr": {"$gt": ["$_id", 2]}}, {"$or": [{"_id": 1}, {"_id": 8}]}]):
            tag = f"{name}-{i}-{j}"
            sort = {"_id": -1}
            yield f"ordered-find-{tag}", {"find": name, "filter": q, "sort": sort, "batchSize": 2, **opts}, []
            yield f"ordered-agg-{tag}", aggregate([{"$match": q}, {"$sort": sort}], 2, name, **opts), []


def view(name, prefix):
    for i, hint in enumerate([{"$natural": 1}, "category", "multi", KEY]):
        yield f"{prefix}-{i}", {"find": name, "hint": hint, "batchSize": 3, "projection": {
            **META, "k": 1, "n": 1, "hits": 1, "mark": 1, "chosen": 1,
        }}, []


def check(db, command, reply):
    if "validate" in command:
        normalize(db, command, reply)


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = []
            for n, (spec, default) in enumerate([(CLUSTER, None), (NAMED, WEAK)]):
                name = f"c{n}"
                insert = {"insert": name, "documents": DOCS}
                setup = [{"create": name, "clusteredIndex": spec, **locale(default)}, insert,
                         {"createIndexes": name, "indexes": [INDEX, UNIQUE, MULTI]}]
                records += capture_pipeline(address, client, DB, setup, view(name, f"initial-{n}"))
                records += capture_pipeline(address, client, DB, [], ordered(name, default))
                records += capture_commands(address, client, DB, inputs(name))
                for i, hint in enumerate([None, KEY, "_id_", "tenant", {"$natural": -1}, "category", "multi", "absent"]):
                    for j, loc in enumerate([None, SIMPLE, WEAK]):
                        prefix = f"{n}-{i}-{j}"
                        setup = [{"delete": name, "deletes": [{"q": {}, "limit": 0}]}, insert]
                        records += capture_pipeline(address, client, DB, setup, view(name, f"before-{prefix}"))
                        records += capture_commands(address, client, DB, actions(name, i, hint, j, loc), check)
                        records += capture_pipeline(address, client, DB, [], view(name, f"after-{prefix}"))
            return records
        finally:
            conn.drop_database(DB)


def clustered_writes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
