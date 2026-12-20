"""Finite, deterministic sublanguage for selection, ordering and projection."""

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


def predicate(query, rules):
    require(type(query) is dict, "expected a query document")
    tests = []
    for key, value in query.items():
        simple(key)
        if type(value) is dict:
            fields(value, ["$eq"])
            value = value["$eq"]
        tests.append((key, literal(value)))
        rules.add("query.eq")

    def matches(row):
        for key, expected in tests:
            if key not in row:
                return False
            actual = literal(row[key])
            if type(actual) is not type(expected) or actual != expected:
                return False
        return True

    return matches


def order(rows, spec, rules):
    # Do not impose a tie-breaker on the server. Require a unique final key.
    require(type(spec) is dict and spec and next(reversed(spec)) == "_id",
            "sort requires a unique _id suffix")
    rules.add("query.sort")
    for key, direction in reversed(spec.items()):
        simple(key)
        require(type(direction) is int and direction in (-1, 1), "unsupported direction")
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


def select(rows, request, rules):
    match = predicate(request.get("filter", {}), rules)
    rows = [row for row in rows if match(row)]
    if "sort" in request:
        rows = order(rows, request["sort"], rules)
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


def pipeline(rows, stages, rules):
    require(type(stages) is list, "pipeline must be an array")
    ordered = False
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1, "one stage per document")
        name, arg = next(iter(stage.items()))
        if name == "$match":
            match = predicate(arg, rules)
            rows = [row for row in rows if match(row)]
        elif name == "$sort":
            rows = order(rows, arg, rules)
            ordered = True
        elif name == "$project":
            rows = project(rows, arg, rules)
        elif name in ("$skip", "$limit"):
            require(ordered or len(rows) <= 1, "unordered window")
            require(nat(arg) > 0, "window needs a positive count")
            rows = rows[arg:] if name == "$skip" else rows[:arg]
        else:
            require(False, f"unmodeled pipeline stage {name}")
        rules.add("stage." + name[1:])
    require(ordered or len(rows) <= 1, "unordered result")
    return rows
