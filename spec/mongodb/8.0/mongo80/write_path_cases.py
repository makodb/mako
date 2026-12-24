"""Array offset writes, numeric fields, index ambiguity and post-error validation."""

from .catalog_client import CatalogClient, index_name
from .model import Model


def primary_conflicts():
    yield "first", [{"0": 2}], "a.0"
    yield "last", [2, {"0": 3}], "a.0"
    yield "other", [{"1": 1}, "c"], "a.1"


def ambiguous():
    yield from primary_conflicts()
    yield "partial", [[1], {"0": [1]}], "a.0.0"
    yield "subfield", [{"0": {"c": []}}], "a.0.c"
    yield "inner", [{"b": [{"0": 1}]}], "a.b.0"
    yield "coordinate", [[{"0": 1}]], "a.0.0"
    for depth in range(1, 7):
        yield "depth_" + str(depth), [{"0": [{"0": 1}]}], "a" + ".0" * depth


def controls():
    yield "word", [{"0": 1}], "a.b", None
    yield "negative", [{"-1": 1}], "a.-1", 1
    yield "zeros", [{"00": 1}], "a.00", 1
    yield "overflow", [{"1": 1}], "a.1", 1
    yield "nested", [[1]], "a.0.0", 1
    yield "selected", [[{"b": 1}]], "a.0.b", 1
    yield "named", {"0": {"c": 2}}, "a.0.c", 2


def changes():
    yield "extend", [{"b": 0}, {"b": 1}], "a.2.b"
    yield "padding", [{"b": 0}], "a.2.b"
    yield "empty", [], "a.2"
    yield "object", {"b": 0}, "a.2.b"
    yield "named", {"2": {"b": 1}}, "a.2.b"
    yield "nested", [[1]], "a.0.2"
    yield "inside", [{"b": 1}], "a.0.b"
    yield "slot", [1, 3], "a.0"


def nulls():
    yield "slot", [None], "a.0", "$unset"
    yield "nested", [[None]], "a.0.0", "$unset"
    yield "missing", [], "a.0", "$unset"
    yield "field", {"0": None}, "a.0", "$unset"
    yield "set", [None], "a.0", "$set"
    yield "object", {"0": None}, "a.0", "$set"


def seed(name, item):
    m = Model("write_path_" + name, "items", "catalog_path_" + name)
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "a": item}]})
    return m


def build(m, path):
    m.issue({"createIndexes": m.collection, "indexes": [{"key": {path: 1}, "name": "numeric"}]})


def read(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})


def verify(m):
    m.issue({"listIndexes": m.collection})
    m.issue({"validate": m.collection, "full": True})
    read(m)


def change(m, name, path):
    m.issue({"update": m.collection, "updates": [{"q": {"_id": 1}, "u": {name: {path: 2}}}]})


def conflict_update(m, path):
    change(m, "$set", path)
    verify(m)
    m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "new": True, "update": {"$set": {path: 2}}})
    verify(m)


def histories():
    for name, item, path, op in nulls():
        m = seed("null_" + name, item)
        m.issue({"update": m.collection, "updates": [{"q": {"_id": 1},
                                                      "u": {op: {path: None if op == "$set" else 1}}}]})
        read(m)
        yield m.finish()
    for name, item, path in ambiguous():
        m = seed("index_" + name, item)
        build(m, path)
        verify(m)
        yield m.finish()
    for name, item, path, target in controls():
        m = seed("control_" + name, item)
        build(m, path)
        verify(m)
        if target is not None:
            for hint in ({"$natural": 1}, "numeric"):
                m.issue({"find": m.collection, "filter": {path: target}, "hint": hint})
        yield m.finish()
    for name, item, path in changes():
        m = seed("address_" + name, item)
        for operation in ("$set", "$set", "$unset", "$unset"):
            change(m, operation, path)
            read(m)
        yield m.finish()
    for name, item, path in (("scalar", 1, "a.b"), ("array", [{"b": 1}], "a.b"),
                              ("null", [None], "a.0.b"), ("inner", [{"b": 1}], "a.0.b.x")):
        m = seed("invalid_" + name, item)
        conflict_update(m, path)
        change(m, "$unset", path)
        read(m)
        yield m.finish()
    m = seed("indexed_update", [{}])
    build(m, "a.0.c")
    for path in ("a.0.0", "a.0.0.b"):
        conflict_update(m, path)
    change(m, "$set", "a.1.b.0.0")
    verify(m)
    yield m.finish()
    for name, item, path in primary_conflicts():
        m = seed("insert_" + name, [])
        build(m, path)
        m.issue({"insert": m.collection,
                 "documents": [{"_id": 2, "a": [1]}, {"_id": 3, "a": item}, {"_id": 4, "a": [4]}]})
        verify(m)
        m.issue({"insert": m.collection, "documents": [{"_id": 3, "a": [3]}]})
        verify(m)
        yield m.finish()


def setup(name, item):
    c = CatalogClient("write_path_" + name)
    c.insert([{"_id": 1, "a": item}])
    c.catalog.exists = True
    return c


def clients():
    for name, item, path, op in nulls():
        c = setup("null_" + name, item)
        c.update({"_id": 1}, {op: {path: None if op == "$set" else 1}})
        c.find({}, sort={"_id": 1})
        yield c.finish()
    for name, item, path in primary_conflicts():
        c = setup("index_" + name, item)
        c.create([{"keys": {path: 1}, "options": {"name": "numeric"}}])
        c.indexes()
        c.find({}, sort={"_id": 1})
        yield c.finish()
        c = setup("insert_" + name, [])
        keys = {path: 1}
        c.record("collection_keys_to_index_string", "client.index_name",
                 args={"keys": keys}, name=index_name(keys))
        c.create([{"keys": keys, "options": {}}])
        c.insert([{"_id": 2, "a": item}])
        c.insert([{"_id": 3, "a": [3]}, {"_id": 4, "a": item}, {"_id": 5, "a": [5]}], many=True)
        c.indexes()
        c.find({}, sort={"_id": 1})
        yield c.finish()
    for name, item, path in changes():
        c = setup("address_" + name, item)
        for operation in ("$set", "$set", "$unset", "$unset"):
            c.update({"_id": 1}, {operation: {path: 2}})
            c.find({}, sort={"_id": 1})
        yield c.finish()
