"""Isolated namespaces for collection, index and constraint witnesses."""

from .model import Model


def collections():
    db = "catalog_life"
    m = Model("catalog-lifecycle", "items", db)
    c = m.collection
    listing = {"listCollections": 1, "filter": {"name": c}, "nameOnly": True}
    dbs = {"listDatabases": 1, "filter": {"name": db}, "nameOnly": True}
    m.issue({"create": c})
    m.issue({"insert": c, "documents": [{"_id": 1, "v": 9}]})
    m.issue({"create": c})
    m.issue(listing)
    m.issue(dbs)
    index = {"name": "by_value", "key": {"v": -1}}
    m.issue({"createIndexes": c, "indexes": [index]})
    m.issue({"createIndexes": c, "indexes": [index]})
    m.issue({"listIndexes": c})
    m.issue({"renameCollection": f"{db}.{c}", "to": f"{db}.renamed", "dropTarget": False})
    m.issue(listing)
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": True})
    m.issue({"find": m.collection, "filter": {"_id": 1}})
    m.issue({"listIndexes": m.collection})
    m.issue({"validate": m.collection, "full": False})
    m.issue({"drop": m.collection})
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": True})
    m.issue({"create": m.collection})
    m.issue({"listIndexes": m.collection})
    m.issue({"find": m.collection})
    m.issue({"dropDatabase": 1})
    m.issue(dbs)
    yield m.finish()


def indexes():
    m = Model("catalog-unique", "items", "catalog_keys")
    c = m.collection
    m.issue({"create": c})
    m.issue({"createIndexes": c, "indexes": [
        {"name": "public_id", "key": {"code": 1}, "unique": True},
        {"name": "by_time", "key": {"time": -1}}]})
    m.issue({"insert": c, "documents": [{"_id": 1, "code": "alpha"}, {"_id": 2, "code": "beta"}]},
            sequence="documents")
    for hidden in (True, True, False):
        m.issue({"collMod": c, "index": {"name": "public_id", "hidden": hidden}})
        m.issue({"listIndexes": c})
        m.issue({"insert": c, "documents": [{"_id": 3, "code": "alpha"}]})
        m.issue({"update": c, "updates": [{"q": {"_id": 2}, "u": {"$set": {"code": "alpha"}}}]})
        m.issue({"find": c, "sort": {"_id": 1}})
    m.issue({"dropIndexes": c, "index": "public_id"})
    m.issue({"insert": c, "documents": [{"_id": 3, "code": "alpha"}]})
    m.issue({"dropIndexes": c, "index": "*"})
    m.issue({"listIndexes": c})
    m.issue({"find": c, "sort": {"_id": 1}})
    yield m.finish()

    for sparse in (False, True):
        name = "sparse" if sparse else "dense"
        m = Model("unique-" + name, "items", "catalog_" + name)
        index = {"name": "by_code", "key": {"code": 1}, "unique": True}
        if sparse:
            index["sparse"] = True
        m.issue({"create": c})
        m.issue({"createIndexes": c, "indexes": [index]})
        for doc in ({"_id": 1}, {"_id": 2}, {"_id": 3, "code": None}, {"_id": 4, "code": None}):
            m.issue({"insert": c, "documents": [doc]})
        m.issue({"find": c, "sort": {"_id": 1}})
        yield m.finish()


def validation():
    m = Model("validation-policy", "items", "catalog_validation")
    c = m.collection
    m.issue({"create": c, "validator": {"score": {"$gte": 0}},
             "validationLevel": "strict", "validationAction": "error"})
    m.issue({"insert": c, "documents": [{"_id": 1, "score": 9}]})
    m.issue({"insert": c, "documents": [{"_id": 2, "score": -1}]})
    change = {"update": c, "updates": [{"q": {"_id": 1}, "u": {"$set": {"score": -2}}}]}
    m.issue(change)
    m.issue({"find": c, "sort": {"_id": 1}})
    m.issue({**change, "bypassDocumentValidation": True})
    m.issue({"insert": c, "documents": [{"_id": 2}], "bypassDocumentValidation": True})
    m.issue({"insert": c, "documents": [{"_id": 3}]})
    m.issue({"collMod": c, "validationAction": "warn"})
    m.issue({"insert": c, "documents": [{"_id": 3, "score": -1}]})
    m.issue({"find": c, "sort": {"_id": 1}})
    yield m.finish()


def atomic_errors():
    m = Model("unique-build", "items", "catalog_build")
    c = m.collection
    index = {"name": "k_1", "key": {"k": 1}, "unique": True}
    m.issue({"insert": c, "documents": [{"_id": 1, "k": 1}, {"_id": 2, "k": 1}]})
    m.issue({"createIndexes": c, "indexes": [index]})
    m.issue({"listIndexes": c})
    m.issue({"update": c, "updates": [{"q": {"_id": 2}, "u": {"$set": {"k": 2}}}]})
    m.issue({"createIndexes": c, "indexes": [index]})
    m.issue({"listIndexes": c})
    m.issue({"find": c, "sort": {"_id": 1}})
    m.issue({"findAndModify": c, "query": {"_id": 1}, "update": {"k": 3, "v": 7}, "hint": "_id_"})
    m.issue({"findAndModify": c, "query": {"_id": 1}, "update": {"k": 4}, "new": True,
             "hint": {"_id": 1}, "comment": "replace"})
    m.issue({"findAndModify": c, "query": {"_id": 1}, "remove": True, "hint": "not_installed"})
    m.issue({"find": c, "sort": {"_id": 1}})
    yield m.finish()

    for kind in ("unique", "validation"):
        m = Model("atomic-" + kind, "items", "catalog_" + kind + "_atomic")
        c = m.collection
        m.issue({"insert": c, "documents": [{"_id": 1, "x": "alpha"}]})
        if kind == "unique":
            m.issue({"createIndexes": c, "indexes": [{"key": {"x": 1}, "name": "x_1",
                                                      "unique": True}]})
            m.issue({"findAndModify": c, "query": {"_id": 2}, "upsert": True,
                     "update": {"$set": {"x": "alpha"}}})
        else:
            m.issue({"collMod": c, "validator": {"x": {"$type": "string"}}})
            request = {"findAndModify": c, "query": {"_id": 1}, "update": {"$set": {"x": 7}}}
            m.issue(request)
            m.issue({"find": c, "sort": {"_id": 1}})
            m.issue({**request, "bypassDocumentValidation": True, "new": True})
        m.issue({"find": c, "sort": {"_id": 1}})
        yield m.finish()


def histories():
    return [*collections(), *indexes(), *validation(), *atomic_errors()]
