"""Independent query and expression use of paths through arrays."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .client import Client
from .model import Model
from .terms import Regex


def binary_shapes():
    # All words of length zero to four over array and numeric-key
    # wrappers. The index is its position in breadth-first order.
    result, level = [], [42]
    for _ in range(5):
        result.extend(level)
        level = [[item] for item in level] + [{"0": item} for item in level]
    return [{"_id": i, "a": item} for i, item in enumerate(result)]


def numbered():
    one, two = "a.0", "a.0.0"
    return [{one: 42}, {two: 42}, {one: {"$ne": 42}}, {one: {"$gt": 41}},
            {one: {"$in": [41, 42, 43]}}, {one: {"$nin": [41, 42, 43]}},
            {one: {"$exists": True}}, {one: {"$exists": False}},
            {"a": {"$elemMatch": {"0.0": {"$eq": 42}}}},
            {"$and": [{"_id": {"$lt": 15}}, {one: {"$gt": 41}}]},
            {one: {"$all": [42]}}, {one: {"$all": [{"$elemMatch": {"0": 42}}]}},
            {one: {"$type": "number"}}, {one: {"$mod": [42, 0]}},
            {"$or": [{one: 42}, {"absent": 123}]}, {one: [42]}]


def nullable():
    values = [[{"b": 5}], [{}], [], [{}, {"b": 5}], [5, {"b": 5}], [{"b": None}],
              [{"b": []}], [{"b": [None]}], [5], {"b": None}, None, 5]
    return [{"_id": i, "a": a} for i, a in enumerate(values, 1)] + [{"_id": len(values) + 1}]


def missing():
    return [{"a.b": condition} for condition in
            (None, {"$in": [None]}, {"$ne": None}, {"$nin": [None]}, {"$exists": True},
             {"$exists": False}, {"$type": "null"}, {"$type": "array"}, {"$size": 0},
             5, {"$in": [None, 5]}, {"$not": {"$eq": 5}})]


def nested():
    rows = [5, [3, 5], [[3, 5], [5, 7]], [[[0], [3, 5]], [[0], [5, 7]]], [3, 5, [7, 9]]]
    return [{"_id": i, "a": v} for i, v in enumerate(rows)]


def positional():
    return [{"a.0": {"$elemMatch": {"$eq": v}}} for v in (5, [3, 5])] + [
        {"a.0": {"$elemMatch": {"$in": [5]}}}, {"a.0": 5}, {"a.0": [3, 5]},
        {"a.0": {"$size": 2}}, {"a.0": {"$type": "array"}}]


def regex():
    rows = ["hello", {"0": "hello"}, ["hello", "abc"], [["hello"]], [{"0": "hey"}]]
    return [{"_id": i, "a": v} for i, v in enumerate(rows)]


def huge():
    name = "9223372036854776000"
    values = [42, [42], [0, 42], [{name: 42}]]
    rows = [{"_id": i, "a": {name: v}} for i, v in enumerate(values, 1)]
    return rows, [{"a." + name + suffix: 42} for suffix in ("", ".1", "." + name)]


def branches():
    values = [[{"b": 2}, {"b": 3}], [{"b": 4}, {}, {"b": None}, 1, [2]],
              [{"b": [1, 2]}, {"b": []}, {"b": [4]}],
              [{"b": [{"x": 1}, {"x": 2}, {"z": 3}]}, {"b": [{"x": 4}]}],
              {"b": 5}, {"b": {"x": 6}}, [], [1, 2], [{"0": {"b": 7}}, {"0": {"b": 8}}],
              [[{"b": 9}]], None]
    return [{"_id": i, "a": item} for i, item in enumerate(values)] + [{"_id": len(values)}]


def extraction():
    return project(field="$a.b", again="$$ROOT.a.b", nested="$a.b.x", absent="$a.unknown",
                   numeric="$a.0", numeric_child="$a.0.b", shape={"$type": "$a.b"})


def samples():
    yield "numeric", binary_shapes(), numbered(), "paths.numeric", None
    yield "nullable", nullable(), missing(), "paths.missing", "a.b"
    yield "nested", nested(), positional(), "paths.position", "a.0"
    yield "huge", *huge(), "paths.large", None
    yield "pattern", regex(), [{"a.0": q} for q in ({"$regex": "hello"}, {"$all": [Regex("^hello")]},
                                                   {"$not": Regex("^h")})], "paths.pattern", None
    yield "branches", branches(), [{"a.0.b": {"$gt": 0}}, {"a.b.x": 4}, {"a.b": {"$all": [1, 4]}}], "paths.branches", None


def annotate(model, *rules):
    step = model.steps[-1]
    model.steps[-1] = replace(step, rules=(*step.rules, *rules))


def pipeline(selector):
    return [{"$match": selector}, {"$sort": {"_id": 1}}, {"$project": {"_id": 1}}]


def selection(name, rows, selectors, rule, index, *, family="paths"):
    title = family + "_" + name
    model = Model(title, "entries", "catalog_" + title)
    coll = model.collection
    model.issue({"insert": coll, "documents": rows}, sequence="documents")
    for query in selectors:
        model.issue({"find": coll, "filter": query, "projection": {"_id": 1}, "sort": {"_id": 1},
                     "hint": {"$natural": 1}})
        annotate(model, rule)
        model.issue({"aggregate": coll, "pipeline": pipeline(query), "cursor": {}})
        annotate(model, rule)
    if index:
        model.issue({"createIndexes": coll, "indexes": [{"key": {index: 1}, "name": "path_1"}]})
        for query in selectors:
            model.issue({"find": coll, "filter": query, "projection": {"_id": 1}, "sort": {"_id": 1},
                         "hint": "path_1"})
            annotate(model, rule, family + ".hint")
    model.issue({"find": coll, "sort": {"_id": 1}})
    return model.finish()


def histories():
    for case in samples():
        yield selection(*case)
    h = run("path_extract", branches(), [extraction()])
    insert, query, read = h.steps
    yield replace(h, steps=(insert, replace(query, rules=(*query.rules, "paths.extract")), read))


def client_selection(name, rows, selectors):
    c = Client(name)
    c.insert(rows, many=True)
    for query in selectors:
        c.find(query, projection={"_id": 1}, sort={"_id": 1})
        c.aggregate(pipeline(query))
    c.find({}, sort={"_id": 1})
    return c.finish()


def clients():
    for name, rows, selectors, _, _ in samples():
        yield client_selection("paths_" + name, rows, selectors)
    c = Client("path_extract")
    c.insert(branches(), many=True)
    c.aggregate(extraction(), batchSize=5)
    c.find({}, sort={"_id": 1})
    yield c.finish()
