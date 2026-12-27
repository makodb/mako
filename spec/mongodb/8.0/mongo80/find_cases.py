"""Bounded index scans, record identities and find options across the C boundary."""

from .atomic_client import AtomicClient
from .histories import read_all, seed
from .model import Model


def index(collection):
    return {"createIndexes": collection, "indexes": [{"key": {"v": 1}, "name": "by_v"}]}


def base(name):
    m = Model("options_" + name, "items", "catalog_opts_" + name)
    m.issue({"insert": m.collection, "documents": seed()})
    m.issue(index(m.collection))
    return m


def histories():
    m = base("boundaries")
    read = {"find": m.collection, "sort": {"_id": 1}}
    m.issue({**read, "hint": "by_v", "min": {"v": 20}})
    m.issue({**read, "hint": {"v": 1}, "max": {"v": 40}})
    m.issue({**read, "hint": "by_v", "min": {"v": 20}, "max": {"v": 50},
             "filter": {"group": 1}, "projection": {"v": 1}})
    m.issue({**read, "hint": "_id_", "min": {"_id": 2}, "max": {"_id": 5}})
    for key in ("min", "max"):
        m.issue({**read, key: {"v": 30}})
    m.issue({**read, "hint": "absent_index"})
    read_all(m)
    yield m.finish()

    m = base("paged")
    m.issue({"insert": m.collection, "documents": [
        {"_id": 6, "v": 20}, {"_id": 7, "v": 50}, {"_id": 8, "v": 30}]})
    cursor = m.issue({**read, "sort": {"v": 1, "_id": 1}, "hint": {"v": 1},
                      "min": {"v": 20}, "max": {"v": 50}, "batchSize": 2})
    cursor = m.issue({"getMore": cursor, "collection": m.collection, "batchSize": 2})
    m.issue({"getMore": cursor, "collection": m.collection, "batchSize": 2})
    cursor = m.issue({**read, "sort": {"_id": -1}, "hint": "_id_", "min": {"_id": 2},
                      "max": {"_id": 8}, "filter": {"v": {"$gte": 30}}, "skip": 1, "batchSize": 2})
    m.issue({"getMore": cursor, "collection": m.collection, "batchSize": 2})
    yield m.finish()

    m = base("keys")
    m.issue({**read, "hint": "by_v", "returnKey": False})
    m.issue({**read, "hint": {"v": 1}, "min": {"v": 20}, "max": {"v": 50}, "returnKey": True})
    m.issue({**read, "hint": {"$natural": 1}, "returnKey": True})
    m.issue({**read, "hint": "_id_", "returnKey": True})
    yield m.finish()

    m = base("records")
    m.issue({**read, "showRecordId": True})
    m.issue({**read, "showRecordId": True, "sort": {"_id": -1}, "filter": {"group": 1}})
    m.issue({**read, "showRecordId": False})
    read_all(m)
    yield m.finish()

    m = base("constants")
    for allow in (False, True):
        m.issue({**read, "allowDiskUse": allow, "sort": {"v": -1, "_id": 1}, "maxTimeMS": 0})
    cursor = m.issue({**read, "let": {"floor": 30}, "filter": {"$expr": {"$gte": ["$v", "$$floor"]}},
                      "batchSize": 2})
    m.issue({"getMore": cursor, "collection": m.collection})
    m.issue({**read, "let": {"floor": 20}, "filter": {"$expr": {"$eq": ["$v", "$$floor"]}}})
    yield m.finish()


def clients():
    c = AtomicClient("opts")
    c.insert(seed(), many=True)
    c.setup(index(c.collection))
    order = {"_id": 1}
    c.find({}, sort=order, hint="by_v", min={"v": 20}, max={"v": 50}, returnKey=True)
    c.find({}, sort=order, hint={"$natural": 1}, returnKey=True)
    c.find({}, sort=order)
    for allow in (False, True):
        c.find({}, sort=order, allowDiskUse=allow)
    c.find({"$expr": {"$eq": ["$_id", "$$id"]}}, let={"id": 1})
    yield c.finish()
