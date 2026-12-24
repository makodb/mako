"""Finite numeric reductions and ordered group folds."""

from . import numeric_order, quantiles, selections
from .expressions import MISSING, value
from .object_expressions import merge
from .query import fields, nat, simple
from .reductions import REDUCTIONS, reduce_values
from .terms import Bag, require


def fold(rows, accumulator, ordered, rules, scope, *, role="acc", group_key=None, automatic=False):
    require(type(accumulator) is dict and len(accumulator) == 1, "one accumulator per field")
    name, arg = next(iter(accumulator.items()))
    rules.add(role + "." + name[1:].lower())
    if name == "$accumulator":
        from . import scripting
        require(role == "acc", "script accumulators require a group or bucket")
        return scripting.accumulator(arg, rows, lambda expr, row: value(expr, row, rules, scope),
                                     group_key, rules)
    if name == "$count":
        fields(arg, [])
        return len(rows)
    if name in selections.RANKED:
        return selections.ranked(name, arg, rows, rules, scope)
    if name in quantiles.OPS:
        ps = quantiles.probabilities(name, arg, rules, scope, window=role == "window")
        items = [value(arg["input"], row, rules, scope) for row in rows]
        return quantiles.calculate(name, ps, items, approximate=role == "acc", rules=rules, window=role == "window")
    if name in selections.SLICES | selections.EXTREMA:
        fields(arg, ["input", "n"])
        n = nat(arg["n"])
        require(n > 0, "positive n required")
        require(name in selections.EXTREMA or ordered or len(rows) == 1,
                "firstN and lastN require stable input order")
        return selections.take(name, [value(arg["input"], row, rules, scope) for row in rows], n)
    values = [value(arg, row, rules, scope) for row in rows]
    if name in REDUCTIONS:
        return reduce_values(name, values)
    if name == "$addToSet":
        require(len({type(x) for x in values}) == 1 and type(values[0]) in (int, str),
                "present homogeneous scalar set required")
        return Bag(list(dict.fromkeys(values)))
    require(ordered or len(rows) == 1, "order-dependent accumulator needs a stable stream")
    if name == "$mergeObjects":
        return merge(values)
    if name == "$push":
        if automatic and MISSING in values:
            rules.add("bucket.omit_missing")
            return [v for v in values if v is not MISSING]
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
        if type(key) is dict:
            require(len(key) == 1 and type(next(iter(key.values()))) in (int, str), "one scalar key field")
            token = tuple(key.items())
        elif type(key) in numeric_order.TYPES:
            token = ("number", numeric_order.key(key))
        else:
            require(key is None or type(key) in (bool, str), "present scalar key")
            token = key
        buckets.setdefault(token, (key, []))[1].append(row)
    output = []
    for key, members in buckets.values():
        item = {"_id": key}
        for field, expression in spec.items():
            if field != "_id":
                item[simple(field)] = fold(members, expression, ordered, rules, scope, group_key=spec["_id"])
        output.append(item)
    return output
