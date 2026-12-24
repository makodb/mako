"""Nested projection programs over document, scalar and array inputs."""

from dataclasses import replace

from .client import Client
from .model import Model


def inputs():
    values = [
        [1, {}, {"b": 1}, {"b": 1, "c": 2}, [], [1, {"c": 1}]],
        {"b": {"c": 1, "d": 2}, "c": 2, "other": True},
        [[], [{"b": [[1, 2], {"c": 1, "d": 1}]}]],
        None, 7, [], {}, [1, 2, 3, {"x": 9}, {"2": 7}], {"2": 9},
    ]
    return [{"_id": i, "tag": i + 10, "a": item} for i, item in enumerate(values, 1)] + [
        {"_id": 10, "tag": 20}]


def selections():
    yield "include", [{"a.b": 1}, {"_id": 0, "a.b.c": 1}, {"a.b": 1, "a.c": 1, "tag": 1}]
    yield "exclude", [{"a.b": 0}, {"_id": 0, "a.b.c": 0}, {"a.b": 0, "a.c": 0, "tag": 0}]
    yield "nested", [{"a": {"b": {"c": 1}}}, {"a": {"b": False}}, {"a": {"b": 1}, "a.c": 1}]
    yield "number", [{"_id": 0, "a.2": 1}, {"a.2": 0}, {"a.2": {"$literal": "position"}}]
    yield "computed", [{"a.b": {"$literal": "new"}, "_id": 0}, {"a.b.c": "$tag"},
                       {"a": {"b": "$tag", "c": {"$literal": 0}}}, {"a.b": 1, "a.copy": "$tag"}]
    yield "expressions", [{"a.b": "$tag", "tag": "$_id"}, {"a.c": "$$REMOVE", "a.b": 1},
                          {"a.c": "$missing"}, {"saved": "$a.b", "_id": 0}]


def stages():
    yield "append", [{"$set": {"a.b": "$tag", "tag": 42}}, {"$addFields": {"a.c": "$tag"}}]
    yield "deep", [{"$addFields": {"a.b.c": {"$literal": 1}, "backup": "$a"}}]
    yield "nested", [{"$set": {"a": {"b": {"c": "$tag"}}}}]
    yield "unset", [{"$unset": "a.b"}]
    yield "several", [{"$unset": ["a.b.c", "a.c", "tag"]}]
    yield "remove", [{"$set": {"a.b": "$$REMOVE"}}]
    yield "chain", [{"$set": {"a.b": "$tag", "a.c": "$_id"}}, {"$unset": ["a.b", "tag"]},
                    {"$project": {"a.c": 1}}]


def conflicts():
    yield "prefix", {"a": 1, "a.b": 1}
    yield "reverse", {"a.b": 0, "a": 0}
    yield "inner", {"a.b": 1, "a.b.c": 1}
    yield "same", {"a": {"b": 1}, "a.b": 1}
    yield "inverse", {"a.b": 1, "a": {"b": 1}}
    yield "expression", {"a": {"$literal": 4}, "a.b": 1}
    yield "child", {"a.b": 1, "a": {"$literal": 4}}


def seed(name):
    m = Model("project_" + name, "items", "catalog_project_" + name)
    m.issue({"insert": m.collection, "documents": inputs()}, sequence="documents")
    return m


def read(m, projection, **options):
    m.issue({"find": m.collection, "sort": {"_id": 1}, "projection": projection, **options})


def pipeline(m, stages):
    m.issue({"aggregate": m.collection, "pipeline": [{"$sort": {"_id": 1}}, *stages], "cursor": {}})


def finish(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return m.finish()


def patch():
    return [{"$set": {"a.b": "$tag", "tag": {"$literal": 7}}}, {"$unset": "a.c"}]


def histories():
    for name, specs in selections():
        m = seed(name)
        for spec in specs:
            read(m, spec)
            pipeline(m, [{"$project": spec}])
        yield finish(m)
    for name, stages_ in stages():
        m = seed("stage_" + name)
        pipeline(m, stages_)
        yield finish(m)
    for name, spec in conflicts():
        m = seed("collision_" + name)
        for selector in ({}, {"_id": -1}):
            read(m, spec, filter=selector)
            pipeline(m, [{"$match": selector}, {"$project": spec}])
        yield finish(m)
    m = seed("hint")
    for indexed in (False, True):
        if indexed:
            m.issue({"createIndexes": m.collection, "indexes": [{"key": {"a.b": 1}, "name": "ab"}]})
        for spec in ({"a.b": 1, "_id": 0}, {"a.b.c": 1}, {"a.c": 0}):
            read(m, spec, hint="ab" if indexed else {"$natural": 1})
            step = m.steps[-1]
            m.steps[-1] = replace(step, rules=(*step.rules, "project.index"))
    yield finish(m)
    m = seed("update")
    m.issue({"update": m.collection, "updates": [{"q": {}, "u": patch(), "multi": True}]})
    yield finish(m)
    m = seed("images")
    for after in (False, True):
        m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "fields": {"a.b": 1, "tag": 1},
                 "new": after, "update": [{"$set": {"a.b": "$tag", "tag": "$_id"}}]})
    yield finish(m)


def clients():
    sort = {"_id": 1}
    for name, specs in selections():
        c = Client("project_" + name)
        c.insert(inputs(), many=True)
        for spec in specs:
            c.find({}, sort=sort, projection=spec, batchSize=4)
            c.aggregate([{"$sort": sort}, {"$project": spec}], batchSize=4)
        c.find({}, sort=sort)
        yield c.finish()
    c = Client("project_stages")
    c.insert(inputs(), many=True)
    for _, operations in stages():
        c.aggregate([{"$sort": sort}, *operations], batchSize=4)
    c.update({}, patch(), many=True)
    c.find({}, sort=sort, batchSize=4)
    yield c.finish()
