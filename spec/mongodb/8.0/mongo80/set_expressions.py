"""Set and boolean operations. Nested arrays remain single elements."""

from . import bson_types, numeric_order
from .predicate import equals
from .terms import Bag, Undefined, require


SETS = {"$setUnion", "$setIntersection", "$setDifference", "$setEquals", "$setIsSubset"}
LOGIC = {"$and", "$or", "$not", "$anyElementTrue", "$allElementsTrue"}


def boolean(item):
    from .expressions import MISSING
    if item is MISSING or item is None or item is False or type(item) is Undefined:
        return False
    if type(item) in numeric_order.TYPES:
        return numeric_order.key(item) != numeric_order.key(0)
    # Even an empty string or array is true. Reject unresolved symbolic
    # terms instead of relying on the language's default truth value.
    bson_types.name(item)
    return True


def logical(name, items):
    require(name in LOGIC, "logical operator")
    if name == "$not":
        require(len(items) == 1, "one negated expression")
        return not boolean(items[0])
    if name in ("$anyElementTrue", "$allElementsTrue"):
        require(len(items) == 1 and type(items[0]) is list, "one array operand")
        items = items[0]
    values = [boolean(v) for v in items]
    return all(values) if name in ("$and", "$allElementsTrue") else any(values)


def member(v, items):
    return any(equals(v, candidate) for candidate in items)


def unique(items):
    result = []
    for v in items:
        if not member(v, result):
            result.append(v)
    return result


def combine(name, arrays):
    require(name in SETS and len(arrays) >= 2, "at least two set expressions")
    require(name not in ("$setDifference", "$setIsSubset") or len(arrays) == 2, "two operands")
    # A bag from a nested set expression may be used here because no
    # argument position depends on the order within its array.
    arrays = [x.members if type(x) is Bag else x for x in arrays]
    require(all(type(items) is list for items in arrays), "array operands")
    first, *rest = [unique(items) for items in arrays]
    if name == "$setEquals":
        return all(len(first) == len(other) and all(member(x, other) for x in first) for other in rest)
    if name == "$setIsSubset":
        return all(member(v, rest[0]) for v in first)
    if name == "$setDifference":
        return Bag([v for v in first if not member(v, rest[0])])
    if name == "$setIntersection":
        return Bag([v for v in first if all(member(v, other) for other in rest)])
    return Bag(unique([v for items in arrays for v in items]))
