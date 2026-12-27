"""Queries, constraints, migrations and recovery for the JSON Schema subset."""

from .atomic_client import AtomicClient
from .client import Client
from .conversion_cases import docs
from .model import Model
from .terms import Long, Millis, ObjectId


def field(spec):
    return {"$jsonSchema": {"bsonType": "object", "required": ["v"], "properties": {"v": spec}}}


def interval():
    return {"title": "step", "description": "bounded half steps", "type": "number",
            "minimum": -1, "maximum": 3, "exclusiveMinimum": True, "multipleOf": 0.5}


def typed():
    return docs(1, Long(42), "value", 1.5, True, None, {}, [1], Millis(0), ObjectId(bytes(range(12))))


def text():
    return {"type": "string", "minLength": 2, "maxLength": 4, "pattern": "^a."}


def arrays():
    return docs([], [0], [1, 1], [0, 1, 2], [0, 1, 3, 4], [True, 1], [1, "a"], [1, "a", True],
                [1, "a", False, 1], [1, None], [1, Long(1)], None)


def tuple_rule(extra):
    return {"type": "array", "items": [{"bsonType": "int"}, {"type": "string"}],
            "minItems": 1, "additionalItems": extra}


def objects():
    return docs({}, {"x": 1}, {"x": 1, "y": 2}, {"x": 1, "y": None}, {"x": 2, "y": 0},
                {"x": 1, "extra": 8}, {"x": 1, "extra": "abc", "y": 1}, {"x": "v", "y": 2},
                {"x": 1, "y": 2, "z": True}, {"z": 1}, {"y": 0})


def object_rule():
    return {"type": "object", "minProperties": 1, "maxProperties": 2,
            "properties": {"x": {"type": "number"}, "y": {"type": ["number", "null"]}},
            "patternProperties": {"^x": {"maximum": 1}}, "additionalProperties": False}


def dependency():
    return {"type": "object", "dependencies": {"x": ["y"], "y": {"properties": {"x": {"enum": [1]}},
                                                                  "required": ["x"]}}}


def query(name, data, specs):
    m = Model("schema_" + name, "schema_" + name)
    c = m.collection
    m.issue({"insert": c, "documents": data})
    for spec in specs:
        m.issue({"find": c, "filter": field(spec), "sort": {"_id": 1}})
    m.issue({"aggregate": c, "pipeline": [{"$match": field(specs[0])}, {"$sort": {"_id": 1}}], "cursor": {}})
    m.issue({"find": c, "filter": {"$nor": [field(specs[0])]}, "sort": {"_id": 1}})
    return m.finish()


def invalid():
    for name in ("$schema", "$ref", "definitions", "id", "format", "default"):
        yield {name: {} if name == "definitions" else "disabled"}
    yield {"type": "integer"}
    yield {"otherKeyword": True}
    yield {"required": ["a", "a"]}
    yield {"properties": {"absent": {"type": "integer"}}}
    yield {"oneOf": []}
    yield {"multipleOf": 0}
    yield {"exclusiveMinimum": True}
    yield {"required": "x"}


def rejections():
    m = Model("schema_syntax", "syntax", "catalog_schema_errors")
    c = m.collection
    for spec in invalid():
        m.issue({"find": c, "filter": {"$jsonSchema": spec}})
    m.issue({"create": c, "validator": field({"type": "integer"})})
    m.issue({"listCollections": 1, "filter": {"name": c}, "nameOnly": True})
    m.issue({"create": c, "validator": field({"type": "string"})})
    m.issue({"collMod": c, "validator": field({"$ref": "other"})})
    m.issue({"insert": c, "documents": docs(1)})
    m.issue({"insert": c, "documents": docs("ok")})
    m.issue({"find": c})
    return m.finish()


def migrate():
    m = Model("schema_fix", "fix")
    c = m.collection
    m.issue({"insert": c, "documents": [*docs(1, 0, 3.25, True, 2, "str"), {"_id": 7}]})
    bad = {"$nor": [field(interval())]}
    m.issue({"update": c, "updates": [{"q": bad, "u": {"$set": {"invalid": True}}, "multi": True}]})
    m.issue({"find": c, "sort": {"_id": 1}})
    m.issue({"delete": c, "deletes": [{"q": bad, "limit": 0}]})
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def lifecycle(level="moderate", reopen=False):
    name = "schema_" + ("reopen" if reopen else level)
    m = Model(name, "items", "catalog_" + name)
    c = m.collection
    m.issue({"insert": c, "documents": docs("old", 1)})
    m.issue({"collMod": c, "validator": field(interval()), "validationLevel": level, "validationAction": "error"})
    if reopen:
        m.issue({"fsync": 1, "lock": False})
    m.issue({"find": c, "sort": {"_id": 1}}, reopen_before=reopen)
    for key, value in ((1, "still invalid"), (2, "invalid"), (1, 2.5), (1, 3.25)):
        m.issue({"update": c, "updates": [{"q": {"_id": key}, "u": {"$set": {"v": value}}}]})
        m.issue({"find": c, "filter": {"_id": key}})
    m.issue({"insert": c, "documents": [{"_id": 3, "v": 0.25}]})
    m.issue({"insert": c, "documents": [{"_id": 3, "v": 0.25}], "bypassDocumentValidation": True})
    m.issue({"findAndModify": c, "query": {"_id": 3}, "update": {"$set": {"v": -2}}, "new": True})
    m.issue({"collMod": c, "validationLevel": "strict"})
    m.issue({"findAndModify": c, "query": {"_id": 3}, "update": {"$set": {"v": -3}}})
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def histories():
    yield query("types", typed(), [{"bsonType": ["int", "long"]}, {"bsonType": ["date", "objectId"]},
                                  {"type": "number"}, {"type": ["boolean", "null", "object"]},
                                  {"bsonType": ["array", "bool"]}, {"type": "string"}])
    yield query("numbers", docs(-1, -0.5, 0, 0.25, 0.5, 2.5, 3, 4, None, "x"),
                [interval(), {"minimum": -1, "maximum": 3, "exclusiveMaximum": True}])
    yield query("text", docs("a", "ab", "aÿ", "a😀", "azzz", "abcde", "xa2", None),
                [text(), {"pattern": "a."}, {"maxLength": 2}])
    yield query("arrays", arrays(), [{"type": "array", "items": {"type": "number"}, "uniqueItems": True,
                                      "minItems": 1, "maxItems": 3},
                                     tuple_rule(False), tuple_rule({"type": "boolean"}),
                                     {"type": "array", "uniqueItems": True}])
    yield query("objects", objects(), [object_rule(), dependency(),
                                      {"type": "object", "properties": {"x": {}},
                                       "additionalProperties": {"type": "number"}}])
    yield query("combine", docs(0, 1, 2, 3, 4, "x", None, True), [
        {"oneOf": [{"enum": [1, 2]}, {"enum": [2, 3]}]},
        {"allOf": [{"type": "number"}, {"not": {"enum": [1, 2]}}]},
        {"anyOf": [{"enum": ["x", 2]}, {"type": "boolean"}]}])
    yield rejections()
    yield migrate()
    yield lifecycle("strict")
    yield lifecycle()


def clients():
    c = Client("schema_types")
    c.insert(typed(), many=True)
    c.find(field({"bsonType": ["int", "long", "double"]}), sort={"_id": 1}, batchSize=2)
    c.aggregate([{"$match": field({"type": "number"})}, {"$sort": {"_id": 1}}])
    c.count(field({"type": "number"}))
    yield c.finish()
    c = Client("schema_fix")
    c.insert(docs(1, 3.25, True, "str", None), many=True)
    bad = {"$nor": [field(interval())]}
    c.update(bad, {"$set": {"invalid": True}}, many=True)
    c.find({}, sort={"_id": 1})
    c.delete(bad, many=True)
    c.find({}, sort={"_id": 1})
    yield c.finish()
    c = AtomicClient("schema_moderate")
    c.insert(docs("old", 1), many=True)
    c.setup({"collMod": c.collection, "validator": field(interval()), "validationLevel": "moderate"})
    for i, x in ((1, "invalid"), (1, 1.5), (1, 1.25), (2, -1)):
        c.modify("findOneAndUpdate", {"filter": {"_id": i}, "update": {"$set": {"v": x}},
                                      "returnDocument": "After"})
    c.find({}, sort={"_id": 1})
    yield c.finish()
