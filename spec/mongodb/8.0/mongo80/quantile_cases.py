"""Exact quartile positions, caller order, and degenerate group distributions."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .client import Client
from .conversion_cases import docs
from .terms import Long
from .window_cases import ordered, stage


def operands(path, ps=None):
    arg = {"input": path, "method": "approximate"}
    probabilities = [0.75, 0, 0.5, 1, 0.25, 0.5] if ps is None else ps
    return {"center": {"$median": arg}, "quantiles": {"$percentile": {**arg, "p": probabilities}}}


def arrays():
    return docs([62, 81, 80, 75, 68], [12, -2, 4, None, 1, "a", 0, True], [Long(4)],
                [1, 1, 5, 1, 7], [0.5, 8, -4, 7, Long(3)], [4, 7, 0, 8, 1, 3, 2, 6, 5])


def samples():
    return [{"_id": n, "part": i, "v": v} for n, (i, v) in enumerate([
        (1, 7), (1, 1), (2, 15), (1, 3), (2, 10), (2, 20), (1, 4), (1, 0), (2, 18), (2, -1),
        (1, None), (2, "ignored")], 1)]


def constants():
    return [{"_id": i, "part": p, "v": n} for i, (p, n) in enumerate([
        (1, 5), (2, -3), (1, 5), (1, None), (2, -3), (1, "ignored"), (2, -3), (3, 2.5)], 1)]


def grouped(ps=None):
    return [{"$group": {"_id": "$part", **operands("$v", [1, 0.1, 0, 0.95] if ps is None else ps)}},
            {"$sort": {"_id": 1}}]


def window():
    return ordered(stage(operands("$v"), {"_id": 1}))


def histories():
    yield run("percentile_arrays", arrays(), [project(**operands("$v")), project(**operands("$v", [0.5]))])
    yield run("percentile_fields", docs(9, 1, 0), [project(**operands(["$v", 3, 5, 7, 1]))])
    yield run("percentile_group", constants(), [grouped()])
    yield run("percentile_group_zero", [{"_id": i, "part": 1, "v": 0} for i in range(2)], [grouped()])
    yield run("percentile_group_inner", constants(), [grouped([0.9, 0.2, 0, 0.5, 0.2])])
    for tag, values in (("positive", (10, 5, 27)), ("negative", (-10, -5, -27)), ("zero", (-10, -5, 0))):
        ends = {"$percentile": {"input": "$v", "method": "approximate", "p": [1, 0, 1]}}
        yield run("percentile_edges_" + tag, docs(*values), [[{"$group": {"_id": None, "ends": ends}}]])
    yield run("percentile_window", samples(), [window()])
    yield run("percentile_rolling", constants(), [
        ordered(stage({k: {**v, "window": {kind: [-4, 0]}} for k, v in operands("$v").items()},
                      {"_id": 1})) for kind in ("documents", "range")])
    bad = [("below", {"$percentile": {"input": "$v", "p": [-0.1], "method": "approximate"}}),
           ("above", {"$percentile": {"input": "$v", "p": [0.5, 1.1], "method": "approximate"}}),
           ("text", {"$percentile": {"input": "$v", "p": ["x"], "method": "approximate"}}),
           ("missing", {"$percentile": {"input": "$v", "method": "approximate"}}),
           ("choice", {"$percentile": {"input": "$v", "p": [0.5], "method": "exact"}}),
           ("median", {"$median": {"input": "$v", "method": "exact"}}),
           ("method", {"$median": {"input": "$v"}})]
    yield run("quantile_bad_expression", arrays(), [project(result=spec) for _, spec in bad])
    yield run("quantile_bad_group", constants(), [[{"$group": {"_id": None, "result": spec}}] for _, spec in bad])
    yield run("quantile_bad_window", constants(), [ordered(stage({"result": spec}, {"_id": 1})) for _, spec in bad])


def clients():
    for name, data, pipe in (("quantile_expr", arrays(), project(**operands("$v"))),
                             ("quantile_acc", constants(), grouped()), ("quantile_frame", samples(), window())):
        c = Client(name)
        c.insert(data, many=True)
        c.aggregate(pipe, batchSize=5)
        h = c.finish()
        if name == "quantile_acc":
            call = h.steps[1]
            h = replace(h, steps=(h.steps[0], replace(call, rules=(*call.rules, "client.quantile_maximum"))))
        yield h
