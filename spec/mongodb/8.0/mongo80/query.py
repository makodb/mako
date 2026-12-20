"""Finite, deterministic sublanguage for selection, ordering and projection."""

from . import collation
from .predicate import members, path_values, predicate
from .terms import require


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
    require(all(values), "present distinct fields")
    if len(parts) > 1:
        rules.add("query.path")
    if any(type(v) is list for group in values for v in group) or any(p.isdecimal() for p in parts):
        rules.add("read.distinct_array")
    items = [v for group in values for v in members(group)]
    require(not mode or all(type(v) is int for v in items), "collated distinct projects integer keys")
    require(all(type(v) in (str, int) for v in items), "scalar distinct values")
    return list(dict.fromkeys(items))


def order(rows, spec, rules, mode=None, *, allow_unique=False):
    # Do not impose a tie-breaker on the server. Require a unique final key.
    require(type(spec) is dict and spec, "explicit sort required")
    last = next(reversed(spec))
    if last != "_id":
        require(allow_unique and rows and all(type(row.get(last)) is int for row in rows)
                and len({row[last] for row in rows}) == len(rows), "unique integer suffix required")
    rules.add("query.sort")
    for key, direction in reversed(spec.items()):
        simple(key)
        require(type(direction) is int and direction in (-1, 1), "unsupported direction")
        if mode and mode["locale"] == "en_US" and key != "_id":
            rules.add("collation.numeric")
            rows = sorted(rows, key=lambda row: collation.sort_key(row.get(key), mode), reverse=direction < 0)
        else:
            require(all(type(row.get(key)) is int for row in rows), "sort requires int32 keys")
            rows = sorted(rows, key=lambda row: row[key], reverse=direction < 0)
    return rows


def project(rows, spec, rules):
    require(type(spec) is dict and spec, "expected nonempty projection")
    for key, flag in spec.items():
        simple(key)
        require(type(flag) is int and flag in (0, 1), "binary projection flags only")
    modes = {flag for key, flag in spec.items() if key != "_id"}
    require(len(modes) <= 1, "mixed projection")
    include = next(iter(modes), spec.get("_id"))
    rules.add("query.project")
    return [{key: value for key, value in row.items()
             if spec.get(key, key == "_id" or not include)} for row in rows]


def select(rows, request, rules, mode=None):
    match = collation.matcher(request.get("filter", {}), rules, mode)
    rows = [row for row in rows if match(row)]
    if "sort" in request:
        rows = order(rows, request["sort"], rules, mode)
    else:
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
