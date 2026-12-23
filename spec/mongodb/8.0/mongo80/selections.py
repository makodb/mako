"""Ordered prefixes and suffixes, extrema with multiplicity and ranked output."""

from .query import fields, nat, order
from .terms import Bag, Long, require


ENDS = {"$first", "$last"}
SLICES = {"$firstN", "$lastN"}
EXTREMA = {"$minN", "$maxN"}
RANKED = {"$top", "$bottom", "$topN", "$bottomN"}


def take(name, items, n):
    from .expressions import MISSING

    if name in EXTREMA:
        present = [x for x in items if x is not None and x is not MISSING]
        require(all(type(x) in (int, Long) for x in present)
                and len({type(x) for x in present}) <= 1, "uniform integral extrema")
        return Bag(sorted(present, reverse=name == "$maxN")[:n])
    require(name in SLICES, "ordered selection")
    selected = items[:n] if name == "$firstN" else items[-n:]
    return [None if x is MISSING else x for x in selected]


def array(name, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if name in ENDS:
        if type(arg) is list:
            require(len(arg) == 1, "one array operand")
            arg = arg[0]
        items = evaluate(arg)
        if items is None or items is MISSING:
            return None
        require(type(items) is list, "array input for first and last")
        if not items:
            rules.add("selection.absent")
            return MISSING
        return items[0 if name == "$first" else -1]
    fields(arg, ["input", "n"])
    n = evaluate(arg["n"])
    require(type(n) is int, "integral selection count")
    if n < 1:
        raise ExpressionFailure("selection.count")
    items = evaluate(arg["input"])
    if type(items) is not list:
        require(type(items) in (int, str), "non-array scalar input")
        raise ExpressionFailure("selection.input")
    return take(name, items, nat(n))


def ranked(name, arg, rows, rules, scope):
    from .expressions import MISSING, value

    many = name.endswith("N")
    fields(arg, ["sortBy", "output"] + (["n"] if many else []))
    n = nat(arg["n"]) if many else 1
    require(n > 0 and rows, "positive count and nonempty frame")
    # Nested sortBy defines membership only. No pipeline $sort occurred.
    ranked_rows = order(rows, arg["sortBy"], set(), allow_unique=True)
    subset = ranked_rows[:n] if name in ("$top", "$topN") else ranked_rows[-n:]
    output = [value(arg["output"], row, rules, scope) for row in subset]
    require(all(x is not MISSING for x in output), "present ranked outputs")
    return Bag(output) if many else output[0]
