"""Decimal and conditional remainder projections with explicit operand readback."""

from dataclasses import replace
from itertools import product

from . import operator_trials, stable_client
from .aggregate_cases import run
from .array_cases import project
from .client import Call, ClientHistory
from .decimal128 import parse
from .numeric_order_cases import DOUBLE_NAN
from .place_cases import pairs, results
from .terms import Contains, Decimal128, Long, require, same_pattern


PREFIX = "remainder_"
DECIMAL = (parse("Infinity"), parse("-Infinity"), parse("NaN"))
DOUBLE = (float("inf"), -float("inf"), DOUBLE_NAN)
FINITE = (-13, Long(2**53 + 1), -13.25, parse("-13.250"))
ZERO = (0, Long(0), 0.0, -0.0, parse("0"), parse("-0.00"))
RULES = {"special": "modulus.special", "skipped": "modulus.skipped", "chosen": "modulus.chosen"}


def special():
    """Include a decimal and at least one nonfinite value. No zero divisors."""
    for left, right in ((DECIMAL, FINITE + DECIMAL + DOUBLE), (FINITE + DOUBLE, DECIMAL),
                        (FINITE[-1:], DOUBLE), (DOUBLE, FINITE[-1:])):
        yield from product(left, right)


def scenarios(label):
    if label == "special":
        return pairs(special()), [project(remainder={"$mod": ["$v", "$p"]})]
    mod = {"$mod": ["$v", "$p"]}
    if label == "skipped":
        # Each row would fail if its field expression were evaluated.
        # Include an unselected case expression as well as its result.
        rows = pairs(product(FINITE, ZERO))
        return rows, [project(
            first={"$ifNull": ["$missing", "$v", mod]},
            yes={"$cond": [{"$eq": ["$p", 0]}, "$v", mod]},
            no={"$cond": {"if": {"$ne": ["$p", 0]}, "then": mod, "else": "$v"}},
            branch={"$switch": {"branches": [{"case": {"$eq": ["$p", 0]}, "then": "$v"},
                                              {"case": mod, "then": mod}], "default": mod}},
            absent={"$mod": ["$missing", "$p"]}, empty={"$mod": [None, "$p"]})]
    require(label == "chosen", "remainder scenario")
    # The release's field-based ifNull failure uses two doubles.
    rows = [{"_id": 0, "v": 1.0, "p": 0.0}]
    return rows, [project(remainder=expr) for expr in (
        {"$ifNull": [mod, "$p"]},
        {"$cond": [{"$eq": ["$p", 0]}, mod, "$v"]},
        {"$switch": {"branches": [{"case": {"$ne": ["$p", 0]}, "then": "$v"}], "default": mod}})]


def plan(label, *, client=False):
    rows, pipelines = scenarios(label)
    # Both paths can run on a single standalone. Do not reuse fixture keys.
    database = ("c_" if client else "wire_") + PREFIX + label
    h = run(PREFIX + label, rows, pipelines, database=database)
    queries = []
    for step in h.steps[1:-1]:
        expect = step.expect
        if label == "special":
            cursor = expect.fields["cursor"]
            rows = list(results(cursor.fields["firstBatch"]))
            require(all(type(r["remainder"].expected) is Decimal128 for r in rows), "decimal remainder")
            cursor = replace(cursor, fields={**cursor.fields, "firstBatch": rows})
            expect = replace(expect, fields={**expect.fields, "cursor": cursor})
        if label == "chosen":
            require("modulus.zero" in step.rules, "selected zero divisor")
        queries.append(replace(step, rules=(*step.rules, RULES[label]), expect=expect))
    return replace(h, steps=(h.steps[0], *queries, h.steps[-1]))


def monitored(label):
    h = plan(label, client=True)
    calls = []
    for n, step in enumerate(h.steps, 1):
        request, event = operator_trials.simple_command(step, h.profile)
        if "modulus.zero" in step.rules:
            codes = tuple(c.fields["code"].value for c in step.expect.choices)
            require(codes == (16610, 4848403), "published zero divisor codes")
            result = operator_trials.server_failure(operator_trials.failure(codes), event, binding="zero" + str(n))
        else:
            result = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
        calls.append(Call(("client.monitor", "client.remainder_" + label), step.command, request, result))
    return ClientHistory("driver-" + PREFIX + label, tuple(calls))


def histories():
    for label in RULES:
        yield plan(label)


def clients():
    for label in RULES:
        yield monitored(label)


def independent(h, index):
    if not 2 <= index < len(h.steps):
        return False
    plans = stable_client.ordinary(clients()) if type(h) is ClientHistory else histories()
    return any(h.name == other.name and same_pattern(h, other) for other in plans)
