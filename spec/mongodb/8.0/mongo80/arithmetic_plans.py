"""Check arithmetic boundary expressions on controlled query plans."""

from dataclasses import replace

from . import operator_trials, round_types, stable_client
from .aggregate_cases import run
from .client import Call, ClientHistory, ComparedCall
from .decimal128 import parse
from .place_cases import zero_rejections
from .terms import Contains, Elements, Kind, Long, OneOf, SourceReview, Step, ok, require, same_pattern
from .window_cases import ENGINES


PREFIX = "arithmetic_plan_"
MODE = "internalQueryFrameworkControl"
WIRE = ("wire.frame", "wire.body")
FAMILIES = ("round", "directed", "zero")
SHAPES = ("key", "scan", "group")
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


def projected(family, shape):
    require(shape in SHAPES, "registered projection")
    rows, pipelines = scenarios(family)
    if shape == "key":
        return rows, pipelines
    rows = [{**row, "selector": row["_id"]} for row in rows]
    results = []
    for match, projection in pipelines:
        stage = {"$match": {"selector": match["$match"]["_id"]}}
        pipeline = [stage, projection]
        if shape == "group":
            # Each selector occurs exactly once. No ordering decision
            # can affect the first value in this singleton group.
            group = {"_id": "$_id", **{k: {"$first": "$" + k} for k in projection["$project"]}}
            pipeline.append({"$group": group})
        results.append(pipeline)
    return rows, results


def plain(family, suffix, shape="key"):
    rows, pipelines = projected(family, shape)
    plan = run(PREFIX + family + "_" + suffix, rows, pipelines)
    queries = [replace(s, rules=(*s.rules, RULES[family])) for s in plan.steps[1:-1]]
    return replace(plan, steps=(plan.steps[0], *queries, plan.steps[-1]))


def keyed_plan():
    """The release tests allow an IDHACK lookup for a non-simple projection."""
    absent = ("queryPlan", "slotBasedPlan")
    key = Contains({"stage": "IDHACK"}, absent)
    nested = Contains({"stage": Kind.NONEMPTY, "inputStage": key}, absent)
    return ok(queryPlanner=Contains({"optimizedPipeline": True, "winningPlan": OneOf((key, nested))}))


def explain(step, engine, shape="key"):
    """The try setting alone cannot certify a slot-based plan."""
    require(engine in ENGINES and step.command == "aggregate", "controlled projection")
    body = dict(step.request)
    db = body.pop("$db")
    cmd = {"explain": body, "verbosity": "queryPlanner", "$db": db}
    rules = (*WIRE, {"key": "arithmetic.plan", "scan": "arithmetic.scan", "group": "arithmetic.group"}[shape])
    if engine == "forceClassicEngine" and shape == "group":
        stage = Contains({"$group": Contains({"_id": "$_id"})})
        return Step(rules, cmd, ok(stages=Elements(Kind.DOCUMENT, 1, some=stage)))
    if engine == "forceClassicEngine":
        winner = Contains({"stage": Kind.NONEMPTY}, ("slotBasedPlan", "queryPlan"))
    else:
        stage = "GROUP" if shape == "group" else Kind.NONEMPTY
        winner = Contains({"queryPlan": Contains({"stage": stage}),
                           "slotBasedPlan": Contains({"stages": Kind.NONEMPTY})})
    planner = Contains({"optimizedPipeline": True, "winningPlan": winner})
    review = None
    if engine == "trySbeEngine" and shape == "key":
        review = SourceReview("arithmetic.keyed", keyed_plan())
    return Step(rules, cmd, ok(queryPlanner=planner), review=review)


def suffix(engine, shape):
    return engine.lower() if shape == "key" else engine.lower() + "_" + shape


def controlled(family, engine, shape="key"):
    plan = plain(family, suffix(engine, shape), shape)
    set_mode = Step((*WIRE, "arithmetic.mode"), {"setParameter": 1, MODE: engine, "$db": "admin"}, ok())
    confirm = Step((*WIRE, "arithmetic.mode"), {"getParameter": 1, MODE: 1, "$db": "admin"}, ok(**{MODE: engine}))
    queries = plan.steps[1:-1]
    if family in ("round", "directed"):
        rows = plan.steps[0].request["documents"]
        queries = [round_types.compare(q, rows, directed=family == "directed") for q in queries]
    pairs = [s for query in queries for s in (explain(query, engine, shape), query)]
    return zero_rejections(replace(plan, steps=(plan.steps[0], set_mode, confirm, *pairs, plan.steps[-1])))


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
        call = Call(rules, step.command, req, expect)
        if family in ("round", "directed") and step.command == "aggregate":
            call = round_types.monitored(call, plan.steps[0].request["documents"], directed=family == "directed")
        if "modulus.zero" in step.rules:
            rejected = operator_trials.server_failure(operator_trials.failure(None), started)
            call = ComparedCall.alongside(call, "client.modulus_rejection", rejected)
        calls.append(call)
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
            for shape in SHAPES:
                if plan.name == "aggregate-" + PREFIX + family + "_" + suffix(engine, shape):
                    return same_pattern(plan, controlled(family, engine, shape))
    return False


def histories():
    for shape in SHAPES:
        for engine in ENGINES:
            for family in FAMILIES:
                yield controlled(family, engine, shape)


def clients():
    for family in FAMILIES:
        yield monitored(family)
