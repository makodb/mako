"""Comparison in the finite collation-sensitive projection language."""

from . import collation, set_expressions
from .terms import Bag, OneOf, require


COMPARE = {"$cmp", "$eq", "$ne", "$gt", "$gte", "$lt", "$lte"}
ARRAY = {"$in", "$indexOfArray"}
TEXT = {"$indexOfBytes", "$indexOfCP", "$split", "$strcasecmp"}
SCOPE = {"$filter", "$let", "$map", "$reduce", "$zip", "$switch", "$cond"}
ALLOWED = (COMPARE | ARRAY | TEXT | SCOPE | set_expressions.SETS | set_expressions.LOGIC
           | {"$literal", "$ifNull", "$concatArrays", "$size", "$add"})


def supported(expr):
    """Check even branches skipped during evaluation, before the first row."""
    if type(expr) is list:
        return all(supported(child) for child in expr)
    if type(expr) is dict:
        if set(expr) == {"$literal"}:
            return True
        return all(type(k) is str and (not k.startswith("$") or k in ALLOWED)
                   and supported(v) for k, v in expr.items())
    return expr is None or type(expr) in (bool, int, str)


def key(item, mode, rules):
    require(item is None or type(item) in (str, int), "collated scalar values")
    if type(item) is not str:
        return item
    if "numericOrdering" in mode:
        # Preserve the BSON string type even for a numeric comparison key.
        return str(collation.sort_key(item, mode))
    collation.word_rules(mode, rules)
    return collation.word_key(item, mode)


def pair(name, left, right, mode, rules):
    """Return a comparable pair for the shared BSON comparison function."""
    require(name in COMPARE and type(left) is str and type(right) is str, "two collated strings")
    if "numericOrdering" in mode:
        rules.add("collation.digits")
        return collation.sort_key(left, mode), collation.sort_key(right, mode)
    a, b = key(left, mode, rules), key(right, mode, rules)
    require(name in ("$eq", "$ne") or a == b, "order of distinct linguistic keys is outside this profile")
    rules.add("collation.compare")
    return a, b


def matches(item, candidate, mode, rules):
    rules.add("collation.membership")
    return key(item, mode, rules) == key(candidate, mode, rules)


def combine(name, arrays, mode, rules):
    """Perform the algebra on keys and return only observed representatives."""
    require(all(type(a) is list for a in arrays), "concrete arrays for collated set operations")
    rules.add("collation.sets")
    spellings = {}
    keys = []
    for a in arrays:
        vector = []
        for item in a:
            k = key(item, mode, rules)
            vector.append(k)
            spellings.setdefault(k, {})[item] = None
        keys.append(vector)
    result = set_expressions.combine(name, keys)
    if type(result) is bool:
        return result
    members = []
    for k in result.members:
        choices = tuple(spellings[k])
        members.append(choices[0] if len(choices) == 1 else OneOf(choices))
    return Bag(members)
