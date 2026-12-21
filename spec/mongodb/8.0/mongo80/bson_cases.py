"""Wire, recovery and C observations for native BSON tags and comparison order."""

from dataclasses import replace

from . import bson_types, join_cases
from .client import Client, ClientHistory
from .decimal128 import parse
from .model import Model
from .schema_cases import field
from .terms import (Binary, BsonLimit, Code, DBPointer, Long, Millis, ObjectId, Regex,
                    Symbol, Timestamp, Undefined)


LOW, HIGH = BsonLimit.MIN_KEY, BsonLimit.MAX_KEY


def typed():
    data = [LOW, 0.25, "x", {"x": 1}, [LOW, HIGH, 1], Binary(b"binary"), ObjectId(bytes(range(12))),
            True, Millis(-123), None, Regex("^x", "i"), Code("1"), Code("x", {"x": 1}), 7,
            Timestamp(3 << 32 | 1), Long(7), parse("7.00"), HIGH]
    return [{"_id": i, "v": x} for i, x in enumerate(data, 1)] + [
        {"_id": 19}, {"_id": 20, "v": Undefined()}, {"_id": 21, "v": Symbol("α")},
        {"_id": 22, "v": DBPointer("old.source", ObjectId(bytes(range(12))))}]


def scalars():
    values = [HIGH, Binary(b"b"), Long(7), True, Millis(3), LOW, 1.25, None, "a", False, 7,
              Timestamp(2 << 32 | 9), Millis(-1), -2, ObjectId(bytes(range(12))), "A",
              Binary(b"a"), Binary(bytes(16), 4), Binary(b"z" * 16), Timestamp(2 << 32 | 1), LOW]
    return [{"_id": i, "v": x} for i, x in enumerate(values, 1)] + [{"_id": 22}]


def tag(plan, rule, commands):
    return replace(plan, steps=tuple(replace(s, rules=(*s.rules, rule)) if s.command in commands else s
                                     for s in plan.steps))


def aliases():
    return [{"$sort": {"_id": 1}}, {"$project": {"name": {"$type": "$v"}, "numeric": {"$isNumber": "$v"}}}]


def comparisons():
    return [{"$sort": {"v": 1, "_id": 1}},
            {"$project": {"v": 1, "low": {"$cmp": ["$v", LOW]}, "high": {"$cmp": ["$v", HIGH]},
                          "below": {"$lt": ["$v", 0]}, "above": {"$gt": ["$v", "A"]}}}]


def bounds():
    return [{"$group": {"_id": None, "low": {"$min": "$v"}, "high": {"$max": "$v"}}}]


def type_cases(reopen=False):
    m = Model("bson_native_restart" if reopen else "bson_native", "bson_tags_disk" if reopen else "bson_tags")
    c = m.collection
    opts = {"writeConcern": {"w": 1, "j": True}} if reopen else {}
    m.issue({"insert": c, "documents": typed(), **opts}, sequence="documents")
    m.issue({"find": c, "sort": {"_id": 1}}, reopen_before=reopen)
    for code, alias in bson_types.CODES.items():
        for selector in (code, alias):
            m.issue({"find": c, "filter": {"v": {"$type": selector}}, "sort": {"_id": 1}})
    for choices in ([-1, 127], [1, 16, 18, 19], ["javascript", "javascriptWithScope"], "number"):
        m.issue({"find": c, "filter": {"v": {"$type": choices}}, "sort": {"_id": 1}})
    for key in (LOW, HIGH):
        m.issue({"find": c, "filter": {"v": {"$eq": key}}, "sort": {"_id": 1}})
    m.issue({"aggregate": c, "pipeline": aliases(), "cursor": {}})
    plan = tag(m.finish(), "wire.bson_native", ("insert", "find"))
    return tag(plan, "wire.legacy_tags", ("insert", "find"))


def ordered(index):
    name = "indexed" if index else "scan"
    m = Model("bson_sort_" + name, "bson_" + name, "catalog_bson_" + name)
    c = m.collection
    m.issue({"insert": c, "documents": scalars()}, sequence="documents")
    opts = {}
    if index:
        m.issue({"createIndexes": c, "indexes": [{"key": {"v": 1}, "name": "v_1"}]})
        opts = {"hint": "v_1"}
    for sign in (1, -1):
        m.issue({"find": c, "sort": {"v": sign, "_id": 1}, **opts})
    for selector in ({"$type": [-1, 127]}, {"$gt": 0}, {"$lt": "a"}, {"$eq": LOW}, {"$eq": HIGH}):
        m.issue({"find": c, "filter": {"v": selector}, "sort": {"_id": 1}, **opts})
    m.issue({"aggregate": c, "pipeline": bounds(), "cursor": {}})
    m.issue({"aggregate": c, "pipeline": [{"$match": {"v": {"$exists": True}}}, *comparisons()],
             "cursor": {}})
    return tag(m.finish(), "expr.bson_order", ("aggregate",))


def changes():
    return [{"$min": {"low": LOW}, "$max": {"high": HIGH}},
            {"$max": {"low": LOW}, "$min": {"high": HIGH}},
            {"$min": {"low": -999}, "$max": {"high": "later"}},
            {"$max": {"low": 1}, "$min": {"high": 0}}]


def mutations():
    m = Model("bson_update", "bson_extrema")
    c = m.collection
    m.issue({"insert": c, "documents": [{"_id": 1, "low": None, "high": False}, {"_id": 2}]})
    for update in changes():
        m.issue({"update": c, "updates": [{"q": {}, "multi": True, "u": update}]}, sequence="updates")
        m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def validation():
    m = Model("bson_schema", "bson_schema", "catalog_bson_schema")
    c = m.collection
    pattern = field({"bsonType": ["minKey", "maxKey"]})
    m.issue({"create": c, "validator": pattern})
    m.issue({"insert": c, "documents": [{"_id": 1, "v": LOW}, {"_id": 2, "v": [LOW]}]})
    m.issue({"insert": c, "documents": [{"_id": 3, "v": HIGH}, {"_id": 4, "v": -1}]})
    m.issue({"find": c, "filter": pattern, "sort": {"_id": 1}})
    m.issue({"find": c, "sort": {"_id": 1}})
    return tag(m.finish(), "schema.limits", ("create", "insert", "find"))


def legacy():
    return [{"_id": 1, "name": None}, {"_id": 2, "name": Undefined()},
            {"_id": 3, "name": ["a", Undefined()]}, {"_id": 4, "names": ["a", "b"]},
            {"_id": 5, "name": [None]}, {"_id": 6, "name": [Undefined(), None]}]


def null_filters():
    return [{"name": arg} for arg in (None, {"$eq": None}, {"$in": [None]},
                                     {"$type": "undefined"}, {"$type": 6}, {"$type": "null"})]


def migration():
    m = Model("bson_null_equality", "bson_undefined")
    m.issue({"insert": m.collection, "documents": legacy()}, sequence="documents")
    for selector in null_filters():
        m.issue({"find": m.collection, "filter": selector, "sort": {"_id": 1}})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    plan = tag(m.finish(), "query.undefined", ("find",))
    return tag(plan, "wire.legacy_tags", ("insert", "find"))


def join_data():
    return ([{"_id": 1, "item": None}, {"_id": 2}],
            [{"_id": 10, "sku": None}, {"_id": 11, "sku": Undefined()}, {"_id": 12}])


def null_lookup(name):
    join = {**join_cases.equality(name), "pipeline": [{"$sort": {"_id": 1}}]}
    return join_cases.sorted_rows({"$lookup": join})


def histories():
    yield type_cases()
    yield ordered(False)
    yield ordered(True)
    yield mutations()
    yield validation()
    yield migration()
    pair = join_cases.Pair("bson_undefined", *join_data())
    pair.run(null_lookup("stock"))
    yield pair.finish()


def clients():
    c = Client("bson_native")
    c.insert(typed(), many=True)
    c.find({}, sort={"_id": 1}, batchSize=7)
    for selector in ([-1, 127], ["minKey", "maxKey"], "number", [13, 15]):
        c.find({"v": {"$type": selector}}, sort={"_id": 1})
    c.find(field({"bsonType": ["minKey", "maxKey"]}), sort={"_id": 1})
    c.aggregate(aliases(), batchSize=7)
    yield tag(c.finish(), "client.native_types", ("insert", "find", "aggregate"))

    c = Client("bson_order")
    c.insert(scalars()[:-1], many=True)
    c.find({}, sort={"v": 1, "_id": 1}, batchSize=8)
    c.aggregate(comparisons())
    c.aggregate(bounds())
    for change in changes():
        c.update({"_id": 1}, change)
    c.find({"_id": 1})
    yield tag(c.finish(), "client.native_types", ("insert", "find", "aggregate", "update"))

    c = Client("bson_undefined")
    c.insert(legacy(), many=True)
    for selector in null_filters():
        c.find(selector, sort={"_id": 1})
    left, right = Client("legacy_l"), Client("legacy_r")
    local, foreign = join_data()
    left.insert(local, many=True)
    right.insert(foreign, many=True)
    left.aggregate(null_lookup(right.collection), sources={right.collection: list(right.data.values())})
    right.find({}, sort={"_id": 1})
    calls = [*c.calls, left.calls[0], right.calls[0], left.calls[1], right.calls[1]]
    yield tag(ClientHistory("driver-bson_migration", tuple(calls)), "client.undefined",
              ("insert", "find", "aggregate"))
