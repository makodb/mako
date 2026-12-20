"""Disjoint writes, statement-local hints and unbounded CRUD options."""

from .client import Client, example_call
from .model import Model


def start(name):
    m = Model("options_" + name, "items", "catalog_options_" + name)
    docs = [{"_id": i, "k": i, "v": i % 2} for i in range(1, 6)]
    m.issue({"insert": m.collection, "documents": docs, "maxTimeMS": 0,
             "comment": {"phase": "load", "keys": [1, 5]}})
    m.issue({"createIndexes": m.collection, "indexes": [{"name": "by_k", "key": {"k": 1}}]})
    return m


def finish(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return m.finish()


def batch(name, mode):
    m = start(name + "_" + mode)
    key = name + "s"
    hints = ["by_k", "absent_index", {"k": 1}, "absent_index", "_id_"]
    if mode == "success":
        hints = ["by_k", {"k": 1}, "_id_"]
    elif mode == "first":
        hints = ["absent_index", {"k": 1}]
    ops = []
    for i, hint in enumerate(hints, 1):
        args = {"limit": 1} if name == "delete" else {"u": {"$set": {"v": 10 * i}}}
        ops.append({"q": {"k": i}, **args, "hint": hint})
    command = {name: m.collection, key: ops, "maxTimeMS": 0, "comment": ["batch", mode]}
    if mode != "default":
        command["ordered"] = mode != "unordered"
    m.issue(command, sequence=key if mode in ("first", "unordered") else None)
    return finish(m)


def histories():
    for name in ("update", "delete"):
        for mode in ("default", "ordered", "unordered", "first", "success"):
            yield batch(name, mode)

    m = start("reads")
    for name in ("count", "distinct"):
        for hint in ("by_k", {"k": 1}):
            options = {"skip": 1, "limit": 2} if name == "count" else {"key": "v"}
            m.issue({name: m.collection, **options, "query": {"k": {"$gte": 2}},
                     "hint": hint, "maxTimeMS": 0, "comment": {"name": name}})
    yield finish(m)

    m = start("variables")
    m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "update": {"$inc": {"v": 3}},
             "new": True, "maxTimeMS": 0, "comment": "bump"})
    for field, kind, threshold, limit in (("k", "$eq", 3, 1), ("v", "$lt", 1, 0)):
        q = {"$expr": {kind: ["$" + field, "$$target"]}}
        m.issue({"delete": m.collection, "deletes": [{"q": q, "limit": limit}],
                 "let": {"target": threshold}, "comment": threshold, "maxTimeMS": 0})
    yield finish(m)


def clients():
    for name in ("updateOne", "updateMany", "replaceOne", "deleteOne", "deleteMany"):
        c = Client("statements_" + name)
        c.insert([{"_id": i, "x": 10 * i} for i in range(1, 6)], many=True)
        for i, hint in enumerate(("_id_", {"_id": 1}), 1):
            many = name.endswith("Many")
            cmp = "$gte" if many else "$eq"
            q = {"$expr": {cmp: ["$_id", "$$key"]}}
            args = {"filter": q, "let": {"key": 5 - 2 * i if many else i},
                    "hint": hint, "comment": {"step": i}}
            if name == "replaceOne":
                args["replacement"] = {"changed": i}
            elif name.startswith("update"):
                args["update"] = {"$inc": {"x": i}}
            example_call(c, name, args)
            c.find({}, sort={"_id": 1})
        yield c.finish()
