"""Finite integral, exactly representable mixed numeric and ordered group folds."""

from . import selections
from .expressions import MISSING, value
from .object_expressions import merge
from .predicate import NUMBERS
from .query import fields, nat, simple
from .terms import Bag, Long, require


def total(numbers):
    # Avoid reduction-order ambiguity. No cancellation across an overflow
    # boundary and no inexact binary addition in the selected histories.
    if any(type(x) is float for x in numbers):
        require(all(float(x * 2).is_integer() for x in numbers)
                and sum(abs(x) for x in numbers) < 2**51, "exact half-integer sums")
        return float(sum(numbers))
    pos = sum(x for x in numbers if x > 0)
    neg = sum(x for x in numbers if x < 0)
    require(pos < 2**63 and neg >= -(2**63), "int64 overflow")
    if any(type(x) is Long for x in numbers):
        return Long(pos + neg)
    if pos >= 2**31 or neg < -(2**31):
        require(not pos or not neg, "cancellation after overflow")
        return Long(pos + neg)
    return pos + neg


def fold(rows, accumulator, ordered, rules, scope, *, role="acc"):
    require(type(accumulator) is dict and len(accumulator) == 1, "one accumulator per field")
    name, arg = next(iter(accumulator.items()))
    rules.add(role + "." + name[1:].lower())
    if name == "$count":
        fields(arg, [])
        return len(rows)
    if name in selections.RANKED:
        return selections.ranked(name, arg, rows, rules, scope)
    if name in selections.SLICES | selections.EXTREMA:
        fields(arg, ["input", "n"])
        n = nat(arg["n"])
        require(n > 0, "positive n required")
        require(name in selections.EXTREMA or ordered or len(rows) == 1,
                "firstN and lastN require stable input order")
        return selections.take(name, [value(arg["input"], row, rules, scope) for row in rows], n)
    values = [value(arg, row, rules, scope) for row in rows]
    if name in ("$sum", "$avg"):
        numbers = [x for x in values if type(x) in NUMBERS]
        result = total(numbers)
        if name == "$sum":
            return result
        require(abs(result) < 2**52, "large averages")
        return result / len(numbers) if numbers else None
    if name in ("$min", "$max"):
        present = [x for x in values if x is not MISSING and x is not None]
        require(len({type(x) for x in present}) <= 1 and
                all(type(x) in (int, str, Long, float) for x in present), "uniform comparable types")
        return (min if name == "$min" else max)(present, default=None)
    if name == "$addToSet":
        require(len({type(x) for x in values}) == 1 and type(values[0]) in (int, str),
                "present homogeneous scalar set required")
        return Bag(list(dict.fromkeys(values)))
    require(ordered or len(rows) == 1, "order-dependent accumulator needs a stable stream")
    if name == "$mergeObjects":
        return merge(values)
    if name == "$push":
        require(MISSING not in values, "push requires present expressions")
        return values
    values = [None if x is MISSING else x for x in values]
    if name == "$first":
        return values[0]
    if name == "$last":
        return values[-1]
    require(False, f"unknown accumulator {name}")


def group(rows, spec, ordered, rules, scope):
    require(type(spec) is dict and "_id" in spec, "group key required")
    buckets = {}
    for row in rows:
        key = value(spec["_id"], row, rules, scope)
        require(key is None or type(key) in (int, str), "group key must be present and scalar")
        buckets.setdefault(key, []).append(row)
    output = []
    for key, members in buckets.items():
        item = {"_id": key}
        for field, expression in spec.items():
            if field != "_id":
                item[simple(field)] = fold(members, expression, ordered, rules, scope)
        output.append(item)
    return output
