"""Finite BSON types, query type selectors and simple scalar comparison."""

from math import isfinite

from .terms import (Binary, BsonLimit, Code, DBPointer, Decimal128, Long, Millis, ObjectId,
                    Regex, Symbol, Timestamp, Undefined, require)


# The manual lists type selectors as signed numbers. BSON encodes -1 as 0xff.
CODES = {-1: "minKey", 1: "double", 2: "string", 3: "object", 4: "array", 5: "binData",
         6: "undefined", 7: "objectId", 8: "bool", 9: "date", 10: "null", 11: "regex",
         12: "dbPointer", 13: "javascript", 14: "symbol",
         15: "javascriptWithScope", 16: "int", 17: "timestamp", 18: "long", 19: "decimal", 127: "maxKey"}
TYPES = {int: "int", Long: "long", float: "double", bool: "bool", str: "string",
         type(None): "null", list: "array", dict: "object", ObjectId: "objectId",
         Binary: "binData", Millis: "date", Decimal128: "decimal", Timestamp: "timestamp", Regex: "regex",
         Undefined: "undefined", Symbol: "symbol", DBPointer: "dbPointer"}
ALIASES = frozenset(CODES.values()) | {"number"}
NUMBERS = (int, Long, float)


def name(value):
    if type(value) is BsonLimit:
        return "minKey" if value is BsonLimit.MIN_KEY else "maxKey"
    if type(value) is Code:
        return "javascriptWithScope" if value.scope is not None else "javascript"
    require(type(value) in TYPES, "recognized BSON type")
    return TYPES[type(value)]


def selector(value):
    if type(value) is int:
        require(value in CODES, "unmodeled numeric BSON type selector")
        return CODES[value]
    require(type(value) is str and value in ALIASES, "unmodeled BSON type alias")
    return value


def comparison_key(value):
    """Comparable keys for scalar operands and whole integer arrays in reductions."""
    if value is BsonLimit.MIN_KEY:
        return -2, 0
    if value is None:
        return -1, 0
    if type(value) in NUMBERS:
        require(isfinite(value), "finite order")
        return 0, value
    if type(value) is str:
        return 1, value.encode("utf-8")
    if type(value) is list:
        require(all(type(x) is int for x in value), "arrays of int32")
        return 2, tuple(value)
    if type(value) is Binary:
        return 3, (len(value.data), value.subtype, value.data)
    if type(value) is ObjectId:
        return 4, value.data
    if type(value) is bool:
        return 5, value
    if type(value) is Millis:
        return 6, value.value
    if type(value) is Timestamp:
        return 7, value.value
    require(value is BsonLimit.MAX_KEY, "covered comparison types")
    return 8, 0
