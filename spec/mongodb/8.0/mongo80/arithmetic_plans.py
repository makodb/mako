"""Check arithmetic boundary expressions on controlled query plans."""

from dataclasses import replace

from . import operator_trials, stable_client
from .aggregate_cases import run
from .client import Call, ClientHistory
from .decimal128 import parse
from .terms import Contains, Kind, Long, OneOf, Step, ok, require, same_pattern
from .window_cases import ENGINES


PREFIX = "arithmetic_plan_"
MODE = "internalQueryFrameworkControl"
WIRE = ("wire.frame", "wire.body")
FAMILIES = ("round", "directed", "zero")
RULES = {"round": "places.signed_edge", "directed": "directed.edge", "zero": "modulus.edge"}


def operands(family):
    """Store both inputs, also when a release example uses a literal place or zero."""
    require(family in FAMILIES, "registered arithmetic comparison")
    if family == "zero":
        for n in (10, Long(10), 10.0, parse("10.0")):
            for d in (0, Long(0), 0.0, -0.0, parse("0"), parse("-0.00")):
                yield {"v": n, "p": d}
        for n, d in ((-10, -3), (Long(-10), Long(3)), (-10., 3.), (parse("-10"), parse("3"))):
            yield {"v": n, "p": d}
    elif family == "round":
        for p in (-1, -2, -3, -5, -7, -9, -10):
            for n in (2**31 - 1, -(2**31), Long(-(2**31))):
                yield {"v": n, "p": p}
        for n in (2147483644, 2147483645, 2147483646, -2147483644, -2147483645, -2147483646):
            yield {"v": n, "p": -1}
    else:
        for value in ("-123.456", "123.456", "Infinity", "-Infinity", "NaN"):
            for kind in (parse, float):
                yield {"v": kind(value)}


def scenarios(family):
    rows = [{"_id": i, **row} for i, row in enumerate(operands(family))]
    fields = {"round": ({"rounded": {"$round": ["$v", "$p"]}, "cut": {"$trunc": ["$v", "$p"]}},),
              "directed": ({"ceiling": {"$ceil": "$v"}}, {"floor": {"$floor": "$v"}}),
              "zero": ({"remainder": {"$mod": ["$v", "$p"]}},)}
    stages = [[{"$match": {"_id": r["_id"]}}, {"$project": projection}]
              for r in rows for projection in fields[family]]
    return rows, stages


def plain(family, suffix):
    rows, pipelines = scenarios(family)
    plan = run(PREFIX + family + "_" + suffix, rows, pipelines)
    queries = [replace(s, rules=(*s.rules, RULES[family])) for s in plan.steps[1:-1]]
    return replace(plan, steps=(plan.steps[0], *queries, plan.steps[-1]))


def explain(step, engine):
    """The try setting alone cannot certify a slot-based plan."""
    require(engine in ENGINES and step.command == "aggregate", "controlled projection")
    body = dict(step.request)
    db = body.pop("$db")
    if engine == "forceClassicEngine":
        winner = Contains({"stage": Kind.NONEMPTY}, ("slotBasedPlan", "queryPlan"))
    else:
        winner = Contains({"queryPlan": Contains({"stage": Kind.NONEMPTY}),
                           "slotBasedPlan": Contains({"stages": Kind.NONEMPTY})})
    planner = Contains({"optimizedPipeline": True, "winningPlan": winner})
    cmd = {"explain": body, "verbosity": "queryPlanner", "$db": db}
    return Step((*WIRE, "arithmetic.plan"), cmd, ok(queryPlanner=planner))


def controlled(family, engine):
    plan = plain(family, engine.lower())
    set_mode = Step((*WIRE, "arithmetic.mode"), {"setParameter": 1, MODE: engine, "$db": "admin"}, ok())
    confirm = Step((*WIRE, "arithmetic.mode"), {"getParameter": 1, MODE: 1, "$db": "admin"}, ok(**{MODE: engine}))
    pairs = [s for query in plan.steps[1:-1] for s in (explain(query, engine), query)]
    return replace(plan, steps=(plan.steps[0], set_mode, confirm, *pairs, plan.steps[-1]))


def monitored(family):
    """Check the same field operands via the real default C command interface."""
    plan = plain(family, "default")
    calls = []
    for i, step in enumerate(plan.steps):
        req, started = operator_trials.simple_command(step, plan.profile)
        if "modulus.zero" in step.rules:
            codes = tuple(c.fields["code"].value for c in step.expect.choices)
            require(codes == (16610, 4848403), "published zero divisor codes")
            expect = operator_trials.server_failure(operator_trials.failure(codes), started,
                                                    binding="divisorCode" + str(i))
        else:
            require(type(step.expect) is not OneOf, "one positive projection")
            expect = Contains({"events": [started], "success": True, "reply": step.expect}, ("error",))
        rules = ("client.monitor", "client.arithmetic_" + family)
        calls.append(Call(rules, step.command, req, expect))
    return ClientHistory("driver-" + plan.name.removeprefix("aggregate-"), tuple(calls))


def independent(plan, index):
    """Only projections and their plans can be followed by a fresh fixed request."""
    if type(plan) is ClientHistory:
        if not 2 <= index < len(plan.steps):
            return False
        for family in FAMILIES:
            if plan.name == "driver-" + PREFIX + family + "_default":
                return same_pattern(plan, next(stable_client.ordinary([monitored(family)])))
        return False
    if not 4 <= index < len(plan.steps):
        return False
    for family in FAMILIES:
        for engine in ENGINES:
            if plan.name == "aggregate-" + PREFIX + family + "_" + engine.lower():
                return same_pattern(plan, controlled(family, engine))
    return False


def histories():
    for engine in ENGINES:
        for family in FAMILIES:
            yield controlled(family, engine)


def clients():
    for family in FAMILIES:
        yield monitored(family)
