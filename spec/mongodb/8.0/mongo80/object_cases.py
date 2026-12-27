"""Field names are literal keys. Repeated pairs and ordered merges use the last value."""

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .terms import Binary, Long, Millis, ObjectId, fail


def samples():
    return [{"_id": 1, "choice": "k", "obj": {"k": 1, "child": {"k": 2}}},
            {"_id": 2, "choice": "child", "obj": {"child": [1, 2]}},
            {"_id": 3, "choice": "absent", "obj": {}}]


def fields():
    return project(
        selected={"$getField": {"input": "$obj", "field": "$choice"}},
        current={"$getField": "choice"},
        modified={"$setField": {"input": "$obj", "field": "k", "value": "$_id"}},
        removed={"$unsetField": {"input": "$obj", "field": "k"}},
        equivalent={"$setField": {"input": "$obj", "field": "k", "value": "$$REMOVE"}})


def special():
    doc = {"$literal": {"a.b": 4, "a": {"b": 1}, "$tag": 3}}
    dollar = {"$literal": "$tag"}
    return project(
        dotted={"$getField": {"input": doc, "field": "a.b"}},
        prefixed={"$getField": {"input": doc, "field": dollar}},
        changed={"$setField": {"input": doc, "field": "a.b", "value": 10}},
        added={"$setField": {"input": "$obj", "field": dollar, "value": "$_id"}},
        removed={"$unsetField": {"input": doc, "field": dollar}},
        unchanged={"$unsetField": {"input": doc, "field": "a.c"}})


def conversion():
    return project(
        pairs={"$objectToArray": "$obj"}, restored={"$arrayToObject": {"$objectToArray": "$obj"}},
        empty={"$arrayToObject": {"$literal": []}},
        fromPairs={"$arrayToObject": {"$literal": [["key", 1], ["other", None], ["key", 9]]}},
        fromDocuments={"$arrayToObject": {"$literal": [{"k": "a", "v": 2}, {"k": "a", "v": [3]}]}})


def histories():
    yield run("objects", samples(), [fields(), special(), conversion()])
    nullable = run("nullable_objects", [{"_id": 1, "choice": "k"}, {"_id": 2, "choice": "k", "obj": None}],
                   [fields()])
    yield published(nullable, "object.missing_input", [
        {"_id": i, "selected": None, "current": "k", "modified": None, "removed": None, "equivalent": None}
        for i in (1, 2)])
    yield run("explicit_null_object", [{"_id": 1, "choice": "k", "obj": None}], [fields()])
    for name, source in (("missing_object", "$obj"), ("nested_missing_object", {"$getField": "absent"})):
        lookup = {"$getField": {"field": "key", "input": source}}
        h = run(name, [{"_id": 1}], [project(x=lookup)])
        yield published(h, "object.missing_input", [{"_id": 1, "x": None}])
    scalar = {"$getField": {"field": "k", "input": "$obj"}}
    h = run("scalar_input", [{"_id": i, "obj": v} for i, v in enumerate((True, 3, "text"), 1)],
            [project(kind={"$type": scalar}, x=scalar)])
    yield published(h, "object.read_type", fail())
    yield run("missing_object_mutations", [{"_id": 1}], [
        project(added={"$setField": {"field": "k", "input": "$obj", "value": 1}},
                removed={"$unsetField": {"field": "k", "input": "$obj"}})])
    rows = [{"_id": 1, "key": 1, "obj": {"k": 1, "v": 2}},
            {"_id": 2, "key": 1, "obj": None}, {"_id": 3, "key": 1, "obj": {"k": 3}},
            {"_id": 4, "key": 2, "obj": None}]
    yield run("object_merge", rows, [
        project(merged={"$mergeObjects": [{"k": 0}, "$obj", None, {"v": None}]},
                empty={"$mergeObjects": [None, None]}),
        *[[{"$sort": {"_id": direction}}, {"$group": {"_id": "$key", "combined": {"$mergeObjects": "$obj"}}}]
          for direction in (1, -1)],
    ])
    vectors = [{"_id": 1, "objects": [{"x": 1}, None, {"y": 1, "x": 2}]}, {"_id": 2, "objects": []}]
    yield run("object_vector", vectors, [project(merged={"$mergeObjects": "$objects"})])
    values = [None, False, 0, Long(2**40), 0.5, "3", [1, 2], {"x": 1},
              Binary(b"abc", 0), Millis(1234), ObjectId(bytes(range(12)))]
    typed = [{"_id": -1}] + [{"_id": i, "v": v} for i, v in enumerate(values)]
    yield run("object_types", typed, [project(kind={"$type": "$v"}, numeric={"$isNumber": "$v"})])
    bad = [{"$getField": {"input": "$v", "field": "x"}},
           {"$setField": {"input": "$v", "field": "x", "value": 1}},
           {"$unsetField": {"input": "$v", "field": "x"}},
           {"$setField": {"input": "$obj", "field": "$v", "value": 1}},
           {"$unsetField": {"input": "$obj", "field": 5}}]
    h = run("invalid_object_fields", [{"_id": 1, "v": "name", "obj": {"name": 5}}],
            [project(x=spec) for spec in bad])
    yield published(h, "object.read_type", fail())
    yield run("invalid_object_mutations", [{"_id": 1, "v": "name", "obj": {"name": 5}}],
              [project(x=spec) for spec in bad[1:]])


def clients():
    c = Client("object_expressions")
    c.insert(samples(), many=True)
    c.aggregate(conversion(), batchSize=2)
    c.aggregate(fields(), wrapped=True)
    c.aggregate(special())
    c.find({}, sort={"_id": 1})
    yield c.finish()
