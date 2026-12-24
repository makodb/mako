"""Ordered array expressions. Lexical bindings stay local to one element."""

from . import collated_values
from .expressions import ExpressionFailure, MISSING, truth, user_name, value
from .predicate import equals
from .query import fields, simple
from .terms import Bag, Long, require


def offset(n):
    require(type(n) in (int, Long) and -(2**31) <= n < 2**31, "small integer position")
    return int(n)


def as_array(items, nullable=True):
    require(type(items) is not Bag, "a set result has no defined element order")
    if nullable and (items is None or items is MISSING):
        return None
    if type(items) is not list:
        raise ExpressionFailure("array.type")
    return items


def sorted_array(items, spec):
    if type(spec) is int:
        require(spec in (1, -1), "array sort direction")
        require(all(type(v) in (int, str) for v in items) and len({type(v) for v in items}) <= 1,
                "homogeneous scalar sort")
        return sorted(items, reverse=spec < 0)
    require(type(spec) is dict and spec and all(type(v) is dict for v in items), "document sort")
    for k, direction in reversed(spec.items()):
        simple(k)
        require(type(direction) is int and direction in (-1, 1), "document sort direction")
        require(all(type(v.get(k)) in (int, str) for v in items) and len({type(v[k]) for v in items}) <= 1,
                "present homogeneous sort keys")
        items = sorted(items, key=lambda v: v[k], reverse=direction < 0)
    require(len({tuple(v[k] for k in spec) for v in items}) == len(items), "unspecified sort stability")
    return items


INPUT_FIELDS = {
    "$map": (["input", "in"], ["as"]),
    "$filter": (["input", "cond"], ["as", "limit"]),
    "$reduce": (["input", "in", "initialValue"], []),
    "$sortArray": (["input", "sortBy"], []),
}


def array_value(name, arg, row, rules, scope, *, mode=None):
    def evaluate(expr, local=None):
        return value(expr, row, rules, scope if local is None else {**scope, **local}, mode=mode)

    def matches(needle, element):
        if mode:
            return collated_values.matches(needle, element, mode, rules)
        return equals(needle, element)

    if name in INPUT_FIELDS:
        fields(arg, *INPUT_FIELDS[name])
        items = as_array(evaluate(arg["input"]))
        if items is None:
            return None
        if name == "$sortArray":
            return sorted_array(items, arg["sortBy"])
        if name == "$reduce":
            result = evaluate(arg["initialValue"])
            for item in items:
                result = evaluate(arg["in"], {"this": item, "value": result})
                require(result is not MISSING, "present reduction result")
            return result
        var = user_name(arg.get("as", "this"))
        if name == "$map":
            result = [evaluate(arg["in"], {var: item}) for item in items]
            require(all(item is not MISSING for item in result), "present mapped elements")
            return result
        limit = evaluate(arg.get("limit"))
        if limit is not None and offset(limit) < 1:
            raise ExpressionFailure("array.filter_limit")
        result = []
        for item in items:
            if truth(evaluate(arg["cond"], {var: item})):
                result.append(item)
                if len(result) == limit:
                    break
        return result

    if name in ("$size", "$isArray", "$reverseArray"):
        if type(arg) is list:
            require(len(arg) == 1, "one expression argument")
            arg = arg[0]
        items = evaluate(arg)
        if name == "$isArray":
            return type(items) in (list, Bag)
        if name == "$size":
            if type(items) is Bag:
                return len(items.members)
            return len(as_array(items, nullable=False))
        items = as_array(items)
        return list(reversed(items)) if items is not None else None

    if name == "$zip":
        fields(arg, ["inputs"], ["useLongestLength", "defaults"])
        require(type(arg["inputs"]) is list and arg["inputs"], "nonempty zip inputs")
        longest = arg.get("useLongestLength", False)
        require(type(longest) is bool, "boolean zip length convention")
        defaults = evaluate(arg.get("defaults", []))
        require(type(defaults) is list, "zip defaults must be an array")
        if ("defaults" in arg and not longest) or (defaults and len(defaults) != len(arg["inputs"])):
            raise ExpressionFailure("array.zip_defaults")
        vectors = [as_array(evaluate(expr)) for expr in arg["inputs"]]
        if any(items is None for items in vectors):
            return None
        width = (max if longest else min)(map(len, vectors))
        pads = defaults or [None] * len(vectors)
        return [[items[i] if i < len(items) else pad for items, pad in zip(vectors, pads)]
                for i in range(width)]

    require(type(arg) is list, f"unknown expression or non-list arguments for {name}")
    if name == "$range":
        require(len(arg) in (2, 3), "range endpoints and optional stride")
        args = [offset(evaluate(part)) for part in arg]
        if len(args) == 3 and not args[2]:
            raise ExpressionFailure("array.stride")
        result = range(*args)
        require(len(result) <= 1024, "bounded range")
        return list(result)
    if name == "$concatArrays":
        require(len(arg) >= 2, "two or more input arrays")
        vectors = [as_array(evaluate(expr)) for expr in arg]
        if any(items is None for items in vectors):
            return None
        return [x for items in vectors for x in items]
    if name == "$in":
        if len(arg) != 2:
            raise ExpressionFailure("array.membership")
        needle, items = map(evaluate, arg)
        if type(items) is Bag:
            items = items.members
        if type(items) is not list:
            raise ExpressionFailure("array.membership")
        return any(matches(needle, item) for item in items)
    return indexed(name, arg, evaluate, matches)


def indexed(name, arg, evaluate, matches=equals):
    arities = {"$arrayElemAt": (2,), "$slice": (2, 3), "$indexOfArray": (2, 3, 4)}
    require(name in arities and len(arg) in arities[name], f"unknown expression or arity for {name}")
    items = as_array(evaluate(arg[0]))
    if items is None:
        require(name != "$slice", "null slice input")
        return None
    if name == "$arrayElemAt":
        i = offset(evaluate(arg[1]))
        return items[i] if -len(items) <= i < len(items) else MISSING
    if name == "$slice":
        n = offset(evaluate(arg[-1]))
        if len(arg) == 2:
            return items[:n] if n >= 0 else items[n:]
        if n <= 0:
            raise ExpressionFailure("array.slice_count")
        start = offset(evaluate(arg[1]))
        if start < 0:
            start = max(0, len(items) + start)
        return items[start:start + n]
    needle = evaluate(arg[1])
    start = offset(evaluate(arg[2])) if len(arg) >= 3 else 0
    stop = offset(evaluate(arg[3])) if len(arg) == 4 else len(items)
    if min(start, stop) < 0:
        raise ExpressionFailure("array.index_bounds")
    return next((i for i in range(start, min(stop, len(items))) if matches(needle, items[i])), -1)
