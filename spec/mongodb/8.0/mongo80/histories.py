"""Deterministic conformance histories generated solely by the specification."""

from itertools import product

from . import standalone_transactions
from .model import Model
from .terms import Binary, Long, Millis, ObjectId


def seed():
    return [{"_id": i, "group": i % 2, "v": i * 10, "tag": "present"}
            for i in (4, 1, 5, 2, 3)]


def read_all(model):
    model.issue({"find": model.collection, "sort": {"_id": 1}})


def smoke():
    m = Model("framing", "framing", "admin")
    m.issue({"hello": 1})
    for flags in (0, 1 << 31, 1):
        m.issue({"ping": 1}, flags=flags)
    yield m.finish()

    m = Model("typed-roundtrip", "typed")
    m.issue({"insert": m.collection, "documents": [
        {"_id": 1, "on": True, "off": False, "nothing": None, "double": -3.125,
         "small": Long(7), "large": Long(2**54 + 1), "negative": -(2**31),
         "accent": "冬\u0000é", "time": Millis(-12345), "oid": ObjectId(bytes(range(12))),
         "binary": Binary(b"\x00\xff\x10"), "seq": [1, "str", {"a": 1}, []]}]})
    m.issue({"ping": 1})
    read_all(m)
    yield m.finish()


def batches():
    for ordered, name in ((None, "default"), (True, "ordered"), (False, "unordered")):
        m = Model("duplicate-" + name, "dups_" + name)
        m.issue({"insert": m.collection, "documents": [{"_id": 2, "old": True}]})
        batch = {"insert": m.collection, "documents": [
            {"_id": 1}, {"_id": 2, "old": False}, {"_id": 3}]}
        if ordered is not None:
            batch["ordered"] = ordered
        m.issue(batch, sequence="documents")
        read_all(m)
        yield m.finish()

    m = Model("write-effects", "writes")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    m.issue({"update": c, "updates": [
        {"q": {"_id": 1}, "u": {"$set": {"v": 10}}},
        {"q": {"group": 0}, "u": {"$inc": {"v": -2, "edits": 1},
                                    "$unset": {"tag": ""}}, "multi": True},
        {"q": {"_id": 7}, "u": {"$set": {"v": 11}}, "upsert": True},
        {"q": {"_id": 7}, "u": {"$inc": {"v": 1}}, "upsert": True},
    ]}, sequence="updates")
    read_all(m)
    m.issue({"delete": c, "deletes": [
        {"q": {"_id": 8}, "limit": 1}, {"q": {"_id": 7}, "limit": 1},
        {"q": {"group": {"$eq": 1}}, "limit": 0},
    ]}, sequence="deletes")
    read_all(m)
    yield m.finish()


def reads():
    m = Model("query-window", "window")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    m.issue({"find": c, "filter": {"group": {"$eq": 1}}, "sort": {"_id": -1},
             "skip": 1, "limit": 1, "singleBatch": True,
             "projection": {"_id": 0, "v": 1, "absent": 1}})
    m.issue({"find": c, "sort": {"group": 1, "_id": -1}, "limit": 0, "projection": {"tag": 0}})
    m.issue({"find": c, "filter": {"_id": 1}, "projection": {"v": 1}})
    m.issue({"find": c, "filter": {"_id": 99}})
    m.issue({"count": c, "query": {"group": 1}, "skip": 1, "limit": 1})
    m.issue({"distinct": c, "key": "group", "query": {"tag": "present"}})
    yield m.finish()

    m = Model("cursor-lifetime", "pages")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    base = {"find": c, "sort": {"_id": 1}}
    cur = m.issue({**base, "batchSize": 0})
    cur = m.issue({"getMore": cur, "collection": c, "batchSize": 2})
    m.issue({"getMore": cur, "collection": c, "batchSize": 8})
    cur = m.issue({**base, "batchSize": 1})
    m.issue({"killCursors": c, "cursors": [cur]})
    m.issue({"getMore": cur, "collection": c})
    m.issue({**base, "singleBatch": True, "batchSize": 1})
    read_all(m)
    yield m.finish()

    m = Model("aggregate-stream", "stages")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    cur = m.issue({"aggregate": c, "pipeline": [
        {"$match": {"group": 1}}, {"$sort": {"_id": -1}}, {"$skip": 1},
        {"$limit": 2}, {"$project": {"v": 1, "_id": 0}},
    ], "cursor": {"batchSize": 0}})
    m.issue({"getMore": cur, "collection": c})
    read_all(m)
    yield m.finish()


def bounded(depth=3):
    """All histories over insert, duplicate, increment, upsert and erase on one key."""
    for word in product("iude", repeat=depth):
        name = "".join(word)
        m = Model("word-" + name, "bounded_" + name)
        c = m.collection
        for letter in word:
            if letter == "i":
                m.issue({"insert": c, "documents": [{"_id": 1, "n": 0}]})
            elif letter == "d":
                m.issue({"delete": c, "deletes": [{"q": {"_id": 1}, "limit": 1}]})
            else:
                m.issue({"update": c, "updates": [
                    {"q": {"_id": 1}, "u": {"$inc": {"n": 1}}, "upsert": letter == "e"}]})
            m.issue({"find": c, "filter": {"_id": 1}})
        yield m.finish()


def selectors():
    cases = {
        "absence": (
            [{}, {"a": None}, {"a": []}, {"a": [1, None]}, {"a": [3]}, {"a": False}],
            [{"a": term} for term in (None, {"$ne": None}, {"$exists": True}, {"$exists": False},
                                      {"$type": "array"}, {"$type": "null"}, {"$eq": []})]),
        "numeric": (
            [{"n": n} for n in (-7, 0, 1, 3, Long(3), 3.0, True, "3")] + [{}],
            [{"n": term} for term in (3, {"$ne": 3}, {"$in": [1, 3]}, {"$nin": [0, 3]},
                                      {"$gt": 0, "$lte": 3}, {"$gte": 0, "$lt": 3},
                                      {"$mod": [3, -1]}, {"$type": ["bool", "long"]},
                                      {"$type": "number"}, {"$not": {"$gte": 1}})]),
        "array": (
            [{"x": xs} for xs in ([1, 9], [5], [1, 5, 9], [9, 1], [], [3, 3])],
            [{"x": term} for term in (1, [1, 9], {"$gt": 3, "$lt": 7},
                                      {"$elemMatch": {"$gt": 3, "$lt": 7}}, {"$all": [9, 1]},
                                      {"$all": []}, {"$size": 2}, {"$in": [1, 5]})]
            + [{"x.0": 1}]),
        "nested": (
            [{"a": [{"k": "A", "v": 2}, {"k": "B", "v": 6}]},
             {"a": [{"v": 6, "k": "A"}]}, {"a": [{"k": "A", "v": 6}]},
             {"a": {"k": "A", "v": 6}}, {}],
            [{"a.k": "A", "a.v": 6}, {"a": {"$elemMatch": {"k": "A", "v": 6}}},
             {"a.0.v": 2}, {"a": {"k": "A", "v": 6}}, {"a.k": {"$exists": False}}]),
        "logic": (
            [{"s": s} for s in ("Apple", "pear", "APPLE", "pineapple", "apple")] + [{}],
            [{"s": {"$regex": "^Ap"}}, {"s": {"$regex": "apple", "$options": "i"}},
             {"$or": [{"s": "pear"}, {"s": "apple"}]},
             {"$and": [{"s": {"$exists": True}}, {"s": {"$ne": "Apple"}}]},
             {"$nor": [{"s": "pear"}, {"s": "APPLE"}]}]),
    }
    for name, (docs, predicates) in cases.items():
        m = Model("select-" + name, "select_" + name)
        m.issue({"insert": m.collection,
                 "documents": [{"_id": i, **d} for i, d in enumerate(docs)]}, sequence="documents")
        for test in predicates:
            m.issue({"find": m.collection, "filter": test, "sort": {"_id": 1},
                     "projection": {"_id": 1}})
        yield m.finish()


def mutations():
    m = Model("ordered-modifiers", "mutations")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    changes = [
        {"q": {"group": 1}, "sort": {"v": -1, "_id": 1}, "u": {"$set": {"tag": "first"}}},
        {"q": {"_id": 2}, "u": {"_id": 2, "other": 7}},
        {"q": {"_id": 2}, "u": {"other": 7, "reset": True}},
        {"q": {"_id": 2}, "u": {"$min": {"other": 9, "added": 2},
                                  "$max": {"big": 11}, "$mul": {"missing": 4}}},
        {"q": {"_id": 2}, "u": {"$max": {"other": 9}, "$mul": {"added": 7},
                                  "$min": {"big": -1}}},
        {"q": {"_id": 2}, "u": {"$rename": {"added": "missing", "absent": "left"}}},
        *[{"q": {"_id": 2}, "u": {"$bit": {"other": {op: mask}}}}
          for op, mask in (("xor", 2), ("and", 3), ("or", 8))],
    ]
    for change in changes:
        m.issue({"update": c, "updates": [change]})
        read_all(m)
    yield m.finish()

    m = Model("atomic-images", "atomic")
    c = m.collection
    m.issue({"insert": c, "documents": seed()}, sequence="documents")
    m.issue({"findAndModify": c, "query": {"group": 1}, "sort": {"_id": -1},
             "update": {"$inc": {"v": 2}}, "fields": {"v": 1}})
    m.issue({"findAndModify": c, "query": {"_id": 5}, "update": {"$inc": {"v": 3}}, "new": True})
    m.issue({"findAndModify": c, "query": {"_id": 5}, "update": {"$set": {"v": 55}}})
    for key, after in ((8, False), (9, True), (9, False)):
        m.issue({"findAndModify": c, "query": {"_id": key}, "upsert": True, "new": after,
                 "update": {"$setOnInsert": {"first": int(after)}, "$inc": {"visits": 1}}})
    m.issue({"findAndModify": c, "query": {"group": 0}, "sort": {"_id": 1}, "remove": True})
    m.issue({"findAndModify": c, "query": {"_id": 2}, "remove": True})
    read_all(m)
    yield m.finish()


def array_writes():
    m = Model("array-modifiers", "edits")
    c = m.collection
    m.issue({"insert": c, "documents": [{"_id": 1, "a": [4, 1, 3, 1], "other": "keep"}]})
    for change in [
        {"$set": {"info.city.code": 3}},
        {"$push": {"a": {"$slice": -4, "$sort": 1, "$position": 1, "$each": [6, 2, 5]}}},
        {"$push": {"a": {"$position": 1, "$each": [2, 1]}}},
        {"$pop": {"a": -1}}, {"$pop": {"a": 1}},
        {"$push": {"a": 5}}, {"$pull": {"a": {"$gt": 4}}},
        {"$pullAll": {"a": [1, 4]}}, {"$addToSet": {"tags": "v"}},
        {"$addToSet": {"tags": {"$each": ["v", "v"]}}},
    ]:
        m.issue({"update": c, "updates": [{"q": {"_id": 1}, "u": change}]})
        read_all(m)
    yield m.finish()

    m = Model("position-selection", "positions")
    c = m.collection
    m.issue({"insert": c, "documents": [
        {"_id": 1, "v": [1, 3, 3], "a": [{"p": 2}, {"p": 7}, {"p": 9}]},
        {"_id": 2, "v": [4], "a": [{"p": 4}]},
    ]}, sequence="documents")
    for op in [
        {"q": {"v": 3}, "u": {"$set": {"v.$": 8}}},
        {"q": {}, "u": {"$inc": {"v.$[]": 1}}, "multi": True},
        {"q": {}, "u": {"$inc": {"a.$[item].p": -1}}, "multi": True,
         "arrayFilters": [{"item.p": {"$gte": 7}}]},
        {"q": {"_id": 1}, "u": {"$pull": {"a": {"p": {"$gt": 5}}}}},
    ]:
        m.issue({"update": c, "updates": [op]})
        read_all(m)
    m.issue({"findAndModify": c, "query": {"_id": 1}, "new": True,
             "update": {"$set": {"v.$[n]": 0}}, "arrayFilters": [{"n": {"$gt": 3}}]})
    read_all(m)
    yield m.finish()


def pipeline_writes():
    m = Model("pipeline-writes", "pipeline_writes")
    c = m.collection
    m.issue({"insert": c, "documents": seed()})
    m.issue({"update": c, "let": {"g": 1, "target": 20}, "updates": [
        {"q": {"$expr": {"$eq": ["$group", "$$g"]}}, "multi": True,
         "u": [{"$set": {"earlier": "$v", "v": "$$target"}}, {"$unset": "tag"},
               {"$addFields": {"equal": {"$eq": ["$v", "$earlier"]}}}]},
    ]})
    read_all(m)
    m.issue({"update": c, "updates": [
        {"q": {"_id": 2}, "c": {"mark": 18}, "u": [{"$set": {"chosen": "$$mark"}}]},
        {"q": {"_id": 3}, "c": {"mark": 21}, "u": [{"$set": {"chosen": "$$mark"}}]},
    ]})
    read_all(m)
    for pipeline in (
        [{"$project": {"v": 1, "marker": {"$literal": 1}}}],
        [{"$replaceRoot": {"newRoot": {"_id": "$_id", "old": "$v"}}}],
        [{"$replaceWith": {"_id": "$_id", "v": "$old"}}],
        [{"$set": {"v": "$v"}}],
    ):
        m.issue({"update": c, "updates": [{"q": {"_id": 1}, "u": pipeline}]})
        read_all(m)
    for after in (False, True):
        m.issue({"findAndModify": c, "let": {"id": 2, "mark": int(after)},
                 "query": {"$expr": {"$eq": ["$_id", "$$id"]}}, "new": after,
                 "update": [{"$set": {"mark": "$$mark"}}]})
        read_all(m)
    yield m.finish()


def histories():
    return [*smoke(), *batches(), *reads(), *selectors(), *mutations(), *array_writes(),
            *pipeline_writes(), *bounded(), *standalone_transactions.histories()]


def storage_histories():
    m = Model("reopen-journal", "journal")
    c = m.collection
    wc = {"w": 1, "j": True}
    m.issue({"insert": c, "documents": seed(), "writeConcern": wc}, sequence="documents")
    m.issue({"find": c, "sort": {"_id": 1}}, reopen_before=True)
    m.issue({"update": c, "updates": [{"q": {"_id": 3}, "u": {"$inc": {"v": 7}}}],
             "writeConcern": wc})
    m.issue({"delete": c, "deletes": [{"q": {"group": 0}, "limit": 0}], "writeConcern": wc})
    m.issue({"find": c, "sort": {"_id": 1}}, reopen_before=True)
    yield m.finish()

    m = Model("reopen-flush", "flushed")
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "v": Long(9)}]})
    m.issue({"fsync": 1, "lock": False})
    m.issue({"find": m.collection, "filter": {"_id": 1}}, reopen_before=True)
    yield m.finish()
