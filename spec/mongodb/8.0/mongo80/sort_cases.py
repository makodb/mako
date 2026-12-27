"""Array sort keys, dotted compound paths, multiple plans and parallel-array errors."""

from dataclasses import replace
from itertools import product

from .client import Client
from .model import Model
from .terms import Undefined


def rows(values):
    return [{"_id": i, "a": v} for i, v in enumerate(values, 1)]


def basic():
    docs = rows([1, Undefined(), None, {}, [], [0, 1, 2], [[1, 2], [3, 4]], None, [Undefined()]])
    del docs[7]["a"]
    return docs


def double_path():
    return rows([{"b": 2}, {"b": []}, {"b": [2, 3]}, {"c": 1}, [], [{"b": [5]}],
                 [{"b": [4, 5]}, {"b": 7}], [{"b": [1, 3]}, {"b": [2, 5]}],
                 [{"b": []}, {"b": [1, 3]}], {"b": [[1, 2], [3, 4]]},
                 [{"b": [[1, 2], [3, 4]]}, {"b": [[5, 6], [7, 8]]}]])


def triple_path():
    return rows([{"b": {"c": 2}}, {"b": {"c": []}}, [{"b": []}, {"b": {"c": []}}],
                 [{"b": {"c": 1}}], {"b": [{"c": 3}, {"d": 1}]}, {"b": [{"c": [5]}]}, [],
                 {"b": [{"c": [1, 3]}, {"c": [2, 5]}]}, [{"b": [{"c": []}, {"c": [1, 3]}]}]])


def siblings(*, inner=False):
    pairs = [(4, 1, 1, 2), (2, 1, 4, 2), (6, 1, 9, 2), (4, 1, 5, 3), (2, 1, 7, 3),
             (5, 1, 3, 3), (7, 2, 2, 3), (3, 2, 8, 3), (8, 2, 6, 3)]
    if inner:
        pairs = [([4, 1], 1, [1, 5], 2), (2, [1, 3], 4, [2, 4]), ([6, 4], 1, [9, 7], 2),
                 (4, [1, 2], 5, [3, 2]), ([2, 3], 1, [7, 6], 3), (5, [], 3, 3),
                 ([], 2, 2, 3), (3, [2], 8, [3]), ([8], 2, [6], 3)]
    return rows([[{"b": x, "c": y}, {"b": z, "c": w}] for x, y, z, w in pairs])


def directions(field, second="_id"):
    return [{field: left, second: right, **({} if second == "_id" else {"_id": 1})}
            for left, right in product((1, -1), repeat=2)]


def fixtures():
    yield "array", rows([[7, 11], [8, 9, 10], [1, 2], [12, 4], [13, 11]]), {"a": {"$gt": 9}}, \
        directions("a"), "sort.filter", "a"
    yield "kinds", basic(), {}, directions("a"), "sort.kinds", None
    yield "double", double_path(), {}, directions("a.b"), "sort.dotted", "a.b"
    yield "triple", triple_path(), {}, directions("a.b.c"), "sort.dotted", None
    yield "siblings", siblings(), {}, directions("a.c", "a.b"), "sort.correlated", None
    yield "prefix", siblings(), {}, directions("a.c", "a"), "sort.prefix", None
    yield "inner", siblings(inner=True), {}, directions("a.c", "a.b"), "sort.inner", None
    yield "parent", siblings(inner=True), {}, directions("a.b", "a"), "sort.prefix", None
    yield "position", siblings(inner=True), {}, directions("a.0.b"), "sort.position", None
    yield "first", rows([1, Undefined(), None, {}, [], [1], [[1]]]) + [{"_id": 8}, {"_id": 9, "a": [Undefined()]}], \
        {}, directions("a.0"), "sort.position", None
    values = [(1, [2]), (2, []), ([], 4), ([1], 4), ([2, 3], 2), (2, [3, 5]), (1, [1, 3]), ([1, 2], 3), (2, 3)]
    joined = [{"_id": i, "a": a, "b": b} for i, (a, b) in enumerate(values, 1)]
    yield "alternate", joined, {}, directions("a", "b"), "sort.different", None
    yield "filtered", [*joined, {"_id": 10, "a": [], "b": []}], {"_id": {"$lt": 10}}, \
        directions("a", "b"), "sort.different", None


def pipeline(selector, ordering, limit=False):
    steps = [{"$match": selector}] if selector else []
    steps.append({"$sort": ordering})
    if limit:
        steps.append({"$limit": 3})
    return [*steps, {"$project": {"_id": 1}}]


def issue(m, command, *rules):
    m.issue(command)
    step = m.steps[-1]
    m.steps[-1] = replace(step, rules=(*step.rules, *rules))


def history(name, docs, selector, orderings, rule, index):
    m = Model("sort_" + name, "items", "catalog_sort_" + name)
    coll = m.collection
    m.issue({"insert": coll, "documents": docs}, sequence="documents")
    for indexed in (False, True) if index else (False,):
        if indexed:
            m.issue({"createIndexes": coll, "indexes": [{"key": {index: 1}, "name": "sort_1"}]})
        for ordering in orderings:
            for limit in (False, True):
                opts = {"limit": 3} if limit else {}
                rules = [rule]
                if index:
                    opts["hint"] = "sort_1" if indexed else {"$natural": 1}
                    rules.append("sort.index")
                issue(m, {"find": coll, "filter": selector, "sort": ordering, "projection": {"_id": 1},
                          **opts}, *rules)
                issue(m, {"aggregate": coll, "pipeline": pipeline(selector, ordering, limit), "cursor": {}}, rule)
    m.issue({"find": coll, "sort": {"_id": 1}})
    return m.finish()


def errors():
    yield "top", [{"_id": 1, "a": [], "b": 1}, {"_id": 2, "a": 1, "b": []},
                  {"_id": 3, "a": [], "b": []}], {"a": 1, "b": 1, "_id": 1}
    yield "fields", rows([{"b": [1, 2], "c": [3, 4]}]), {"a.b": 1, "a.c": 1, "_id": 1}
    yield "separate", [{"_id": 1, "a": {"b": [1, 2]}, "c": {"d": [3, 4]}}], {"a.b": 1, "c.d": 1, "_id": 1}


def histories():
    for args in fixtures():
        yield history(*args)
    for name, docs, ordering in errors():
        m = Model("sort_parallel_" + name, "items", "catalog_sort_parallel_" + name)
        m.issue({"insert": m.collection, "documents": docs}, sequence="documents")
        m.issue({"find": m.collection, "sort": ordering})
        m.issue({"aggregate": m.collection, "pipeline": [{"$sort": ordering}], "cursor": {}})
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        yield m.finish()


def clients():
    for name, docs, selector, orderings, _, _ in fixtures():
        c = Client("sort_" + name)
        c.insert(docs, many=True)
        for ordering in orderings:
            c.find(selector, projection={"_id": 1}, sort=ordering)
            c.aggregate(pipeline(selector, ordering), batchSize=3 if name == "array" else 7)
        c.find({}, sort={"_id": 1})
        yield c.finish()
