"""Partial uniqueness, TTL metadata, readbacks and durable boundaries."""

from .catalog_client import CatalogClient
from .catalog_options import definition
from .model import Model
from .terms import Millis


def collection(name, rows):
    m = Model("index_" + name, "items", "catalog_index_" + name)
    m.issue({"insert": m.collection, "documents": rows})
    return m


def inspect(m, reopen=False):
    if reopen:
        m.issue({"fsync": 1, "lock": False})
    m.issue({"find": m.collection, "sort": {"_id": 1}}, reopen_before=reopen)
    m.issue({"listIndexes": m.collection})


def build(m, **options):
    m.issue({"createIndexes": m.collection, "indexes": [definition("tag", **options)]})


def rows():
    return [{"_id": 1, "tag": 4, "score": 8}, {"_id": 2, "tag": 4, "score": 7},
            {"_id": 3, "tag": 4}, {"_id": 4, "tag": 6, "score": 9}]


def partial(reopen=False):
    m = collection("partial_restart" if reopen else "partial", rows())
    selector = {"score": {"$gte": 8}}
    build(m, unique=True, partialFilterExpression=selector)
    inspect(m, reopen)
    c = m.collection
    m.issue({"insert": c, "documents": [{"_id": 5, "tag": 4, "score": 7},
                                        {"_id": 6, "tag": 4, "score": 8}]})
    m.issue({"find": c, "filter": {"tag": 4}, "sort": {"_id": 1}})
    m.issue({"find": c, "filter": {"tag": 4, **selector}, "sort": {"_id": 1}})
    for ident, score in ((2, 8), (1, 7), (2, 8)):
        m.issue({"update": c, "updates": [{"q": {"_id": ident}, "u": {"$set": {"score": score}}}]})
    m.issue({"findAndModify": c, "query": {"_id": 3}, "update": {"$set": {"score": 9}}})
    inspect(m)
    return m.finish()


def filters():
    for i, selection in enumerate(({"score": {"$exists": True}},
                                   {"$or": [{"score": {"$lt": 8}}, {"score": {"$in": [9, 10]}}]},
                                   {"$and": [{"score": {"$type": "int"}}, {"score": {"$gt": 7}}]})):
        m = collection("filter_" + str(i), rows())
        build(m, unique=True, partialFilterExpression=selection)
        inspect(m)
        m.issue({"insert": m.collection, "documents": [{"_id": 5, "tag": 6, "score": 9}]})
        inspect(m)
        yield m.finish()
    m = collection("incompatible", rows())
    for spec in (definition("tag", sparse=True), {"name": "_id_", "key": {"_id": 1}}):
        spec["partialFilterExpression"] = {"score": 9}
        m.issue({"createIndexes": m.collection, "indexes": [spec]})
    inspect(m)
    yield m.finish()


def records():
    future = Millis(4102444800000)
    return [{"_id": 1}, {"_id": 2, "tag": "2000-01-01"}, {"_id": 3, "tag": future},
            {"_id": 4, "tag": [future, Millis(future.value + 8000)]}]


def ttl(reopen=False):
    m = collection("ttl_restart" if reopen else "ttl", records())
    build(m, expireAfterSeconds=0)
    inspect(m)
    build(m, expireAfterSeconds=60)
    inspect(m)
    m.issue({"collMod": m.collection, "index": {"name": "by_tag", "expireAfterSeconds": 60}})
    inspect(m, reopen)
    m.issue({"collMod": m.collection, "index": {"keyPattern": {"tag": 1}, "expireAfterSeconds": 0}})
    m.issue({"insert": m.collection, "documents": [{"_id": 5, "tag": 1}]})
    inspect(m)
    return m.finish()


def convert():
    m = collection("ttl_convert", records())
    build(m)
    build(m, expireAfterSeconds=60)
    inspect(m)
    for seconds in (2**31 - 1, -1):
        m.issue({"collMod": m.collection, "index": {"name": "by_tag", "expireAfterSeconds": seconds}})
        inspect(m)
    return m.finish()


def histories():
    yield partial()
    yield from filters()
    yield ttl()
    yield convert()
    m = collection("ttl_invalid", records())
    build(m, expireAfterSeconds=-1)
    m.issue({"createIndexes": m.collection,
             "indexes": [{"name": "_id_", "key": {"_id": 1}, "expireAfterSeconds": 60}]})
    inspect(m)
    yield m.finish()


def clients():
    c = CatalogClient("filtered_keys")
    c.insert(rows(), many=True)
    c.catalog.exists = True
    c.create([{"keys": {"tag": 1}, "options": {"partialFilterExpression": {"score": {"$gte": 8}},
                                               "unique": True}}])
    c.indexes()
    c.insert([{"_id": 5, "tag": 4}])
    c.insert([{"_id": 6, "tag": 4, "score": 8}])
    c.find({"tag": 4}, sort={"_id": 1})
    yield c.finish()

    c = CatalogClient("ttl_keys")
    c.insert(records(), many=True)
    c.catalog.exists = True
    c.create([{"keys": {"tag": 1}, "options": {"name": "expiry", "expireAfterSeconds": 30}}])
    c.indexes()
    c.find({}, sort={"_id": 1})
    yield c.finish()
