"""Ordering-independent enumeration, hidden indexes and commit quorum."""

from .model import Model


def base(name, profile="standalone"):
    m = Model("indexes_" + name, "items", "catalog_indexes_" + name, profile=profile)
    m.issue({"insert": m.collection, "documents": [
        {"_id": i, "x": i, "y": 10 * i, "z": i % 2} for i in range(1, 5)]})
    return m


def definition(key, **options):
    return {"key": {key: 1}, "name": "by_" + key, **options}


def enumerate_indexes(m, size):
    return m.issue({"listIndexes": m.collection, "cursor": {"batchSize": size},
                    "comment": {"batch": size}})


def pages():
    for size in (1, 2):
        m = base("pages_" + str(size))
        m.issue({"createIndexes": m.collection, "indexes": [
            definition("x", unique=True), definition("y", hidden=True), definition("z")],
            "comment": "build"})
        ref = enumerate_indexes(m, size)
        if size == 1:
            ref = m.issue({"getMore": ref, "collection": m.collection, "batchSize": 1})
        m.issue({"getMore": ref, "collection": m.collection, "batchSize": 9})
        enumerate_indexes(m, 10)
        yield m.finish()

    m = base("kill")
    m.issue({"createIndexes": m.collection, "indexes": [definition("x"), definition("y")]})
    ref = enumerate_indexes(m, 1)
    m.issue({"killCursors": m.collection, "cursors": [ref], "comment": ["cancel", 1]})
    m.issue({"getMore": ref, "collection": m.collection, "batchSize": 4})
    enumerate_indexes(m, 8)
    yield m.finish()


def hidden(reopen=False):
    m = base("hidden_restart" if reopen else "hidden")
    m.issue({"createIndexes": m.collection, "indexes": [definition("x", unique=True, hidden=True)]})
    if reopen:
        m.issue({"fsync": 1, "lock": False})
        m.issue({"find": m.collection, "sort": {"_id": 1}}, reopen_before=True)
    m.issue({"insert": m.collection, "documents": [{"_id": 9, "x": 1}]})
    m.issue({"insert": m.collection, "documents": [{"_id": 10, "x": 8}]})
    for visible in (False, True):
        if visible:
            m.issue({"collMod": m.collection, "index": {"name": "by_x", "hidden": False}})
        enumerate_indexes(m, 7)
        for hint in ("by_x", {"x": 1}):
            m.issue({"find": m.collection, "filter": {"x": {"$gte": 2}}, "hint": hint, "sort": {"_id": 1}})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return m.finish()


def visibility():
    m = base("visible")
    c = m.collection
    m.issue({"createIndexes": c, "indexes": [definition("x")]})
    for enabled in (False, True):
        m.issue({"listDatabases": 1, "filter": {"name": m.database}, "nameOnly": True,
                 "authorizedDatabases": enabled, "comment": "scoped"})
        for names in (True, False):
            m.issue({"listCollections": 1, "filter": {"name": c}, "nameOnly": names,
                     "authorizedCollections": enabled, "comment": {"names": names}})
    m.issue({"dropIndexes": c, "index": "by_x", "comment": "remove"})
    enumerate_indexes(m, 7)
    m.issue({"drop": c, "comment": 3})
    m.issue({"listCollections": 1, "filter": {"name": c}, "nameOnly": True})
    m.issue({"create": c})
    m.issue({"dropDatabase": 1, "comment": ["clear"]})
    m.issue({"listDatabases": 1, "filter": {"name": m.database}, "nameOnly": True})
    return m.finish()


def quorum():
    m = base("quorum", "replica")
    for key, quorum in zip(("x", "y", "z", "other"), ("votingMembers", "majority", 1, 0)):
        m.issue({"createIndexes": m.collection, "indexes": [definition(key)], "commitQuorum": quorum})
        enumerate_indexes(m, 10)
    return m.finish()
