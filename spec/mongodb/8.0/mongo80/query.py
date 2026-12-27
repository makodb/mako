"""Finite, deterministic sublanguage for selection, ordering and projection."""

from . import collation, linguistic, sort_keys
from .bson_types import comparison_key
from .predicate import members, path_values, predicate
from .terms import Long, require


def fields(doc, required, optional=()):
    require(type(doc) is dict, "expected a document")
    require(set(required) <= doc.keys(), f"missing fields {set(required) - doc.keys()}")
    extra = set(doc) - set(required) - set(optional)
    require(not extra, f"unmodeled fields {extra}")


def simple(key):
    require(type(key) is str and key and not key.startswith("$")
            and "." not in key and "\0" not in key, "expected a simple field name")
    return key


def nat(value):
    require(type(value) is int and 0 <= value < 2**31, "expected nonnegative int32")
    return value


def literal(value):
    require(type(value) in (int, str, bool) and
            (type(value) is not int or -(2**31) <= value < 2**31), "expected int32, text or bool")
    return value


def distinct(rows, key, mode, rules):
    require(type(key) is str, "a field path")
    parts = [simple(part) for part in key.split(".")]
    require(all(not p.isdecimal() or p.isascii() and len(p) <= 6 and str(int(p)) == p for p in parts),
            "ordinary array offsets")
    values = [path_values(row, parts) for row in rows]
    if not all(values):
        require(len(parts) == 1, "missing top-level distinct field")
        rules.add("read.distinct_missing")
    if len(parts) > 1:
        rules.add("query.path")
    if any(type(v) is list for group in values for v in group) or any(p.isdecimal() for p in parts):
        rules.add("read.distinct_array")
    items = [v for group in values for v in members(group)]
    if None in items:
        require(len(parts) == 1, "nullable top-level distinct field")
        rules.add("read.distinct_missing")
    require(all(v is None or type(v) in (str, int) for v in items), "scalar distinct values")
    return collation.representatives(items, mode, rules)


def order(rows, spec, rules, mode=None, *, allow_unique=False):
    # Aggregations can repeat _id after an unwind. Never infer a tie-breaker.
    require(type(spec) is dict and spec, "explicit sort required")
    require(allow_unique or next(reversed(spec)) == "_id", "unique _id suffix required")
    rules.add("query.sort")
    require(all(type(k) is str for k in spec), "sort paths")
    numeric = mode and "numericOrdering" in mode
    if any("." in key or (not numeric or key == "_id") and any(type(row.get(key)) is list for row in rows)
           for key in spec):
        require(not mode or mode["locale"] == "simple", "simple path sort")
        paths = [[simple(part) for part in name.split(".")] for name in spec]
        directions = list(spec.values())
        require(all(type(d) is int and d in (-1, 1) for d in directions), "unsupported direction")
        rules.add("query.bson_order")
        return sort_keys.sort(rows, paths, directions)
    ranked = [(row, ()) for row in rows]
    for key, direction in reversed(spec.items()):
        simple(key)
        require(type(direction) is int and direction in (-1, 1), "unsupported direction")
        if numeric and key != "_id":
            from . import numeric_strings
            inputs = [row.get(key) for row, _ in ranked]
            if all(type(x) is str and 0 < len(x) < 10 and x.isascii() and x.isdigit()
                   and (x == "0" or x[0] != "0") for x in inputs):
                rules.add("collation.numeric")
                keys = [collation.sort_key(value, mode) for value in inputs]
            else:
                keys = numeric_strings.extrema(inputs, direction == 1, mode["numericOrdering"], rules)
            ranked = [(row, (value, *suffix)) for value, (row, suffix) in zip(keys, ranked, strict=True)]
        elif linguistic.enabled(mode) and key != "_id":
            rank = linguistic.comparison(mode, rules)
            ranked = [(row, (rank(row.get(key)), *suffix)) for row, suffix in ranked]
        else:
            if any(type(row.get(key)) not in (int, Long) for row in rows):
                require(not mode or mode["locale"] == "simple", "simple scalar sort")
                rules.add("query.bson_order")
            ranked = [(row, (comparison_key(row.get(key)), *suffix)) for row, suffix in ranked]
        ranked.sort(key=lambda pair: pair[1][0], reverse=direction < 0)
    require(len({keys for _, keys in ranked}) == len(ranked), "ambiguous sort ties")
    return [row for row, _ in ranked]


def project(rows, spec, rules):
    require(type(spec) is dict and spec, "expected nonempty projection")
    for flag in spec.values():
        require(type(flag) is int and flag in (0, 1), "binary projection flags only")
    from .project_paths import render
    return render(rows, spec, rules, {}, "find")


def select(rows, request, rules, mode=None, *, ordered=False, expression=None):
    match = collation.matcher(request.get("filter", {}), rules, mode, expression=expression)
    rows = [row for row in rows if match(row)]
    if "sort" in request:
        rows = order(rows, request["sort"], rules, mode)
    elif not ordered:
        require(len(rows) <= 1, "multi-row find requires deterministic order")
    skip = nat(request.get("skip", 0))
    limit = nat(request.get("limit", 0))
    if "skip" in request or "limit" in request:
        rules.add("find.window")
    rows = rows[skip:]
    if limit:
        rows = rows[:limit]
    if "projection" in request:
        rows = project(rows, request["projection"], rules)
    return rows
