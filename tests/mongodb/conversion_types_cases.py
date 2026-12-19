"""BSON source and target types for conversion errors and lazy fallbacks."""
from datetime import datetime
from bson import Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

OID = "64cf0cc883b7e71a31423f47"
SOURCES = [
    1.5, "12", {"k": 2}, [3], Binary(b"hi"), ObjectId(OID), True, datetime(2024, 1, 1),
    None, Regex("hi", "i"), Code("return 1"), Code("return a", {"a": 1}),
    23, Timestamp(5, 2), Int64(60000), Decimal128("123.0"), MinKey(), MaxKey(),
]
TARGETS = [
    "double", "string", "object", "array", "binData", "undefined", "objectId", "bool",
    "date", "null", "regex", "dbPointer", "javascript", "symbol", "javascriptWithScope",
    "int", "timestamp", "long", "decimal", "minKey", "maxKey",
]
ALIASES = {"int": "Int", "long": "Long", "bool": "Bool", "decimal": "Decimal", "double": "Double",
           "date": "Date", "string": "String", "objectId": "ObjectId"}


def cases():
    for i, source in enumerate(SOURCES):
        for j, target in enumerate(TARGETS):
            value = source
            if isinstance(value, str) and not isinstance(value, Code):
                value = {"objectId": OID, "date": "2024-01-01"}.get(target, "12")
            prefix = {"$documents": [{"v": {"$literal": value}}]}
            args = {"input": "$v", "to": target, "format": "hex"}
            for k, extra in enumerate([{}, {"onError": "fallback", "onNull": "empty"}]):
                stage = {"$project": {"out": {"$convert": {**args, **extra}}}}
                yield f"type-{i}-{target}-{k}", aggregate([prefix, stage], (i + j + k) % 3, 1), []
            if target in ALIASES and not (target == "string" and isinstance(value, Binary)):
                stage = {"$project": {"out": {"$to" + ALIASES[target]: "$v"}}}
                yield f"alias-{i}-{target}", aggregate([prefix, stage], 1, 1, apiVersion="1", apiStrict=True), []
    for i, value in enumerate([1, False, {}, [], Timestamp(1, 1), Int64(3)]):
        for j, target in enumerate([9, "date", {"type": "date"}, {"type": 9}]):
            stage = {"$set": {"out": {"$convert": {"input": {"$literal": value}, "to": target}}}}
            yield f"constant-{i}-{j}", aggregate([{"$documents": [{}]}, stage], 1, 1), []

    for i, source in enumerate([1, False, [], {}, ObjectId(OID), Regex("x"), MinKey()]):
        for j, kind in enumerate([0, 3, 4, 5, 7, 9, 10, 13, 15, 17, -1, 127, "missing"]):
            stage = {"$set": {"result": {"$convert": {"input": "$v", "to": kind}}}}
            yield f"code-{i}-{j}", aggregate([{"$documents": [{"v": source}]}, stage], 1, 1), []
        stage = {"$set": {"result": {"$toUUID": "$v"}}}
        yield f"uuid-{i}", aggregate([{"$documents": [{"v": source}]}, stage], 1, 1), []
    for i, (op, good, bad) in enumerate([
        ("$toDate", Int64(60000), 60000), ("$toObjectId", OID, 1),
        ("$toLong", 3, {}), ("$toDecimal", "1.0", []), ("$toInt", 2, datetime(2024, 1, 1)),
    ]):
        for j, batch in enumerate([0, 1, 2]):
            pipeline = [{"$documents": [{"v": good}, {"v": bad}]}, {"$project": {"out": {op: "$v"}}}]
            yield f"cursor-{i}-{j}", aggregate(pipeline, batch, 1), []


def capture(address, client):
    return capture_pipeline(address, client, "conversion_types_probe", [{"dropDatabase": 1}], cases())


def conversion_types_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
