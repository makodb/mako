"""Observe the budget effective on an ordinary find at each public option level."""

from . import fail_points, server_faults, server_retries
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "deadline-options"
DB = "budgets"
COLLECTION = "calls"
LEVELS = ("client", "database", "collection", "operation")
VALUES = (5600, 4100, 2600, 1100)
MATRIX = (("unset", {}), ("deprecated", {"client": 2600}),
          ("extend", {"collection": 150, "operation": 1600}),
          ("wide", {"operation": (1 << 31) + 8192}))


def trials():
    yield from MATRIX
    for i, level in enumerate(LEVELS):
        parents = {LEVELS[i-1]: 150} if i else {}
        yield "inherit_" + level, dict(zip(LEVELS[:i+1], VALUES[:i+1]))
        yield "zero_" + level, {**parents, level: 0}
        yield "negative_" + level, {**parents, level: -1}


def history(name, levels):
    require((name, levels) in tuple(trials()), "registered budget options")
    req = {"observer": "node", "budgetScope": True, "database": DB, "collection": COLLECTION,
           "levels": {level: {"timeoutMS": value} for level, value in levels.items()}}
    if name == "deprecated":
        req["levels"]["client"]["socketTimeoutMS"] = 100
        req["levels"]["operation"] = {"maxTimeMS": 100}
    limit = next((levels[k] for k in reversed(LEVELS) if k in levels), None)
    if limit == -1:
        expected = {"result": "client", "commands": []}
    else:
        expected = {"result": "ok", "commands": ["find"], "valid": True}
        if limit:
            expected["maxTimeMS"] = [Distance(limit - 900, limit)]
        elif limit is None:
            expected["maxTimeMS"] = [None]
        else:
            expected["finite"] = False
        if limit == 0 or name in ("deprecated", "extend"):
            req.update(install=server_retries.fail("find", blockConnection=True, blockTimeMS=400),
                       off=server_faults.OFF)
            expected.update(faults=1, elapsedUS=Distance(350000, min(limit or 3000, 3000) * 1000))
    key = "client.budget_" + name
    step = Check("find", req, (key,), Contains(expected))
    if name == "wide":
        separate = Contains({"result": "server", "commands": ["find"], "valid": False,
                             "maxTimeMS": expected["maxTimeMS"], "code": Distance(1, 2147483647)})
        step = ComparedCall.alongside(Call((key,), "find", req, step.expect), "client.budget_ceiling", separate)
    return Program("budget_scope_" + name, (step,), fail_points.PROFILE, SUITE, 0)


def output(stage, mode):
    require(stage in ("out", "merge") and mode in ("iteration", "cursorLifetime"), "aggregation deadline")
    name = stage + ("_iterate" if mode == "iteration" else "_lifetime")
    req = {"observer": "node", "budgetScope": True, "database": DB, "collection": COLLECTION,
           "levels": {"operation": {"timeoutMode": mode, "timeoutMS": 2600}},
           "pipeline": [{"$" + stage: "saved"}]}
    if mode == "iteration":
        expected = {"result": "client", "commands": [], "stored": False}
    else:
        expected = {"result": "ok", "commands": ["aggregate"], "maxTimeMS": [Distance(1, 2600)],
                    "valid": True, "stored": True}
    step = Check("aggregate", req, ("client.budget_" + name,), Contains(expected))
    return Program("budget_scope_" + name, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return ([history(name, levels) for name, levels in trials()] +
            [output(stage, mode) for stage in ("out", "merge") for mode in ("iteration", "cursorLifetime")])
