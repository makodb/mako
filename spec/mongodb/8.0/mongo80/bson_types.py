"""Finite BSON types, query type selectors and recursive value ordering."""

from dataclasses import dataclass

from . import numeric_order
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


@dataclass(frozen=True)
class PointerKey:
    """The published comparisons place DBPointer between regex and code."""
    value: DBPointer

    def __lt__(self, other):
        require(self == other, "ordering distinct DBPointers is outside the comparison profile")
        return False

    def __le__(self, other):
        return self == other or self < other


def comparison_key(value):
    """Compare whole values. Sort paths apply array selection separately."""
    if value is BsonLimit.MIN_KEY:
        return -3, 0
    if type(value) is Undefined:
        return -2, 0
    if value is None:
        return -1, 0
    if type(value) in numeric_order.TYPES:
        return 0, numeric_order.key(value)
    if type(value) is Symbol:
        value = value.text
    if type(value) is str:
        return 1, value.encode("utf-8")
    if type(value) is dict:
        fields = []
        for key, item in value.items():
            kind, payload = comparison_key(item)
            fields.append((kind, key.encode("utf-8"), payload))
        return 2, tuple(fields)
    if type(value) is list:
        return 3, tuple(comparison_key(x) for x in value)
    if type(value) is Binary:
        # Legacy subtype 2 includes a second int32 in the outer length.
        size = len(value.data) + (4 if value.subtype == 2 else 0)
        return 4, (size, value.subtype, value.data)
    if type(value) is ObjectId:
        return 5, value.data
    if type(value) is bool:
        return 6, value
    if type(value) is Millis:
        return 7, value.value
    if type(value) is Timestamp:
        return 8, value.value
    if type(value) is Regex:
        return 9, (value.pattern.encode("utf-8"), value.options)
    if type(value) is DBPointer:
        return 10, PointerKey(value)
    if type(value) is Code:
        text = value.text.encode("utf-8")
        if value.scope is None:
            return 11, text
        return 12, (text, comparison_key(value.scope))
    require(value is BsonLimit.MAX_KEY, "covered comparison types")
    return 13, 0
