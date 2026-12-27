"""Order statistics, constant arguments and empty frames in the 8.0.38 profile."""

from dataclasses import replace

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .conversion_cases import docs
from .decimal128 import parse
from .model import Model
from .numeric_order_cases import DOUBLE_NAN
from .quantile_cases import grouped, operands
from .terms import Long, Millis
from .window_cases import ordered, stage

RANKS = [0.9, 0.5, 0.1, 0.5, 0.75, 0.25]
EDGE = [1, 0, 0.01, 0.1, 0.5, 0.9, 0.99, 1]
SORT = {"_id": 1}


def parts(*groups):
    rows = []
    for i, group in enumerate(groups, 1):
        for x in group:
            rows.append({"_id": len(rows) + 1, "v": x, "part": i})
    return rows


def mixed():
    return parts([2, 1, "not a number"], [2, 0], [None, False, [1, 2], "skip", Millis(0)],
                 [Long(7), 5, 3, 11], [3.5, 8, 2, 4, 3.5])


def special():
    return parts([DOUBLE_NAN, parse("NaN"), [1], False], [DOUBLE_NAN, 3, Long(-1), parse("2.50")],
                 [float("inf"), -2, 0, float("-inf"), 9], [parse("-NaN"), 0.5], [8, 7])


def window(ps, bounds=None, *, kind="documents", path="$v"):
    fields = operands(path, ps)
    if bounds is not None:
        fields = {k: {**v, "window": {kind: bounds}} for k, v in fields.items()}
    return ordered(stage(fields, SORT))


def values():
    rows = docs(0, "string", None, [3, 9, 1], False, Long(-11), [3, [42, 43], True, 9, -1],
                [], [None, "x", [1, 2]], [4, 7], [1, 2, 3, 4], {"v": 4})
    return [*rows, {"_id": len(rows) + 1}]


def scenarios():
    # Each scenario is its own collection and its own driver program.
    yield "scalars", values(), project(**operands("$v", RANKS)), {}
    yield "scores", docs(list(range(100, 0, -1)), [8, 0, 4, 8], [2, 1]), project(**operands("$v", EDGE)), {}
    yield "uneven", mixed(), grouped(RANKS), {}
    yield "bounded", mixed(), grouped([0, 0.5, 0.9, 1, 0.1, 0]), {}
    yield "nonfinite", special(), grouped(RANKS), {}
    yield "mixed_values", docs([r["v"] for r in special()], [DOUBLE_NAN], [float("-inf"), float("inf")]), \
        project(**operands("$v", EDGE)), {}
    pair = parts([10, 6, 3, 8, 3], [9, 11, 5, 8])
    yield "pairs", pair, window(RANKS, [-1, 0]), {}
    yield "ranges", pair, window(RANKS, [-3, 0], kind="range"), {}
    yield "unbounded", pair, window(EDGE), {}
    yield "group_variable", mixed(), grouped("$$ranks"), {"let": {"ranks": RANKS}}
    yield "window_variable", pair, window(["$$high", 0.5, "$$low"]), {"let": {"high": 0.9, "low": 0.1}}
    ps = {"$concatArrays": [[0.1, 0.5], ["$$high", 0.1]]}
    yield "concat", mixed(), grouped(ps), {"let": {"high": 0.9}}
    inp = {"$concatArrays": ["$v", [{"$add": [42, "$_id"]}]]}
    yield "computed", docs([2, 1], [4], [7, 0, 2]), project(**operands(inp, "$$ps")), {"let": {"ps": RANKS}}


def cases(spec):
    yield "project", project(result=spec)
    yield "group", [{"$group": {"_id": None, "result": spec}}]
    yield "window", ordered(stage({"result": spec}, SORT))


def invalid():
    arg = {"method": "approximate", "input": "$v"}
    for label, p in (("empty", []), ("nan", [0.5, DOUBLE_NAN]), ("inf", [float("inf")]),
                     ("neg_inf", [float("-inf")]), ("null", [None]), ("boolean", [False]),
                     ("low", [0.1, 0.5, -1]), ("high", [0.9, 2]), ("text", [0.9, "invalid"]),
                     ("number", 0.5), ("path", "$v"), ("row", ["$v"]), ("sum", {"$add": [0.1, 0.5]})):
        yield label, {"$percentile": {**arg, "p": p}}
    yield "median_p", {"$median": {**arg, "p": [0.5]}}
    yield "missing_p", {"$percentile": arg}
    for name in ("$median", "$percentile"):
        base = arg if name == "$median" else {**arg, "p": [0.9]}
        prefix = name[1:] + "_"
        yield prefix + "object", {name: "not an object"}
        yield prefix + "extra", {name: {**base, "extra": True}}
        for key in ("method", "input"):
            yield prefix + key, {name: {k: v for k, v in base.items() if k != key}}
        for method in ("discrete", "continuous", False):
            yield prefix + (method or "bool"), {name: {**base, "method": method}}


def bound_case(name, data, pipe, options):
    m = Model("ranks_" + name, "ranks_" + name)
    m.issue({"insert": m.collection, "documents": data}, sequence="documents")
    m.issue({"aggregate": m.collection, "pipeline": pipe, "cursor": {}, **options})
    m.issue({"find": m.collection, "sort": SORT})
    return m.finish()


def histories():
    for name, rows, pipe, options in scenarios():
        yield bound_case(name, rows, pipe, options)
    data = parts([0.25, 0.5])
    for key, ps in (("shape", 0.5), ("content", [True, 0.5])):
        for role, pipe in cases(operands("$v", "$$ps")["quantiles"]):
            yield bound_case("bad_" + role + "_" + key, data, pipe, {"let": {"ps": ps}})
    for key, spec in invalid():
        for role, pipe in cases(spec):
            yield run("rank_" + role + "_" + key, data, [pipe])
    for key, data, bounds in (("nonnumeric", parts(["a", "b", "c"]), None),
                              ("empty", parts([5, 7, 9]), [4, 5])):
        h = run("ranks_" + key, data, [window([0.1, 0.6], bounds)])
        yield published(h, "quantile.window_null", [{**r, "center": None, "quantiles": None} for r in data])


def clients():
    for name, rows, pipe, options in scenarios():
        c = Client("ranks_" + name)
        c.insert(rows, many=True)
        c.aggregate(pipe, batchSize=2, **options)
        h = c.finish()
        call = h.steps[-1]
        yield replace(h, steps=(*h.steps[:-1], replace(call, rules=(*call.rules, "client.ranks"))))
