"""Object access by name, pair conversion, ordered merge and BSON type tests."""

from .bson_types import NUMBERS, name as bson_name
from .query import fields
from .terms import Decimal128, require


UNARY = {"$objectToArray", "$arrayToObject", "$type", "$isNumber"}
ACCESS = {"$getField", "$setField", "$unsetField"}


def merge(objects):
    result = {}
    for item in objects:
        if item is not None:
            require(type(item) is dict, "object or null required")
            result.update(item)
    return result


def pairs(items):
    require(type(items) is list, "array of field-value pairs")
    require(len({type(item) for item in items}) <= 1, "one pair encoding per array")
    doc = {}
    for item in items:
        if type(item) is dict:
            fields(item, ["k", "v"])
            name, val = item["k"], item["v"]
        else:
            require(type(item) is list and len(item) == 2, "two-element pair")
            name, val = item
        require(type(name) is str and "\0" not in name, "literal key")
        doc[name] = val
    return doc


def object_value(name, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if name in UNARY:
        if type(arg) is list:
            require(len(arg) == 1, "one operand required")
            arg = arg[0]
        item = evaluate(arg)
        if name == "$type":
            if item is MISSING:
                return "missing"
            return bson_name(item)
        if name == "$isNumber":
            return type(item) in (*NUMBERS, Decimal128)
        if name == "$arrayToObject":
            return pairs(item)
        require(type(item) is dict, "object required")
        return [{"k": k, "v": v} for k, v in item.items()]
    if name == "$mergeObjects":
        objects = evaluate(arg)
        require(type(objects) is list, "object list operand")
        return merge(objects)
    require(name in ACCESS, "object field operator")
    if name == "$getField":
        if type(arg) is str or type(arg) is dict and set(arg) == {"$literal"}:
            arg = {"field": arg}
        fields(arg, ["field"], ["input"])
    else:
        fields(arg, ["field", "input"] + (["value"] if name == "$setField" else []))
        if type(arg["field"]) is str and arg["field"].startswith("$"):
            raise ExpressionFailure("object.constant")
        require(type(arg["field"]) in (int, str) or
                type(arg["field"]) is dict and set(arg["field"]) == {"$literal"}, "fixed field name")
    key = evaluate(arg["field"])
    if type(key) is not str:
        raise ExpressionFailure("object.constant")
    doc = evaluate(arg.get("input", "$$CURRENT"))
    if doc is MISSING or doc is None:
        if name == "$getField" and doc is MISSING:
            rules.add("object.absent_input")
            return MISSING
        return None
    if type(doc) is not dict:
        if name == "$getField":
            require(type(doc) in (int, str, bool), "boolean, integer or string input")
            rules.add("object.scalar_input")
            return MISSING
        raise ExpressionFailure("object.input")
    if name == "$getField":
        return doc.get(key, MISSING)
    result = dict(doc)
    if name == "$unsetField" or arg["value"] == "$$REMOVE":
        if name == "$setField":
            evaluate(arg["value"])
        result.pop(key, None)
    else:
        item = evaluate(arg["value"])
        require(item is not MISSING, "explicit assignment or removal")
        result[key] = item
    return result
