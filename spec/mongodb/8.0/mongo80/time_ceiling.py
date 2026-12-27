"""Check the published maxTimeMS ceiling separately from the wider IDL declaration."""

from dataclasses import replace

from . import legacy_fields as legacy
from .client import ComparedCall
from .decimal128 import parse
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .placement import cursor
from .terms import Contains, Long, SourceReview, Step, Undefined, ok


SUITE = "time-ceiling"
PREFIX = "max_time_range_"
MAX = (1 << 31) - 1


def numbers(value):
    if -(1 << 31) <= value <= MAX:
        yield value
    yield from (Long(value), float(value), parse(str(value)))


def samples():
    for n in (0, MAX):
        for value in numbers(n):
            yield value, "allowed"
    for value in numbers(-1):
        yield value, "negative"
    for n in (MAX + 1, MAX + 8193, 1 << 32):
        for value in numbers(n):
            yield value, "wide"
    for value in (0.1, -0.1, Undefined(), "", True, {}):
        yield value, "invalid"


def history(command, driver):
    db = legacy.Case("time_limit_" + command + ("_c" if driver else "_wire"))
    db.seed()
    ping = command == "ping"
    query = {"ping": 1} if ping else legacy.command(command)
    good = ok() if ping else cursor([legacy.ONE], db.db + "." + legacy.COLL)
    for value, outcome in samples():
        rule = "option.time_" + outcome
        expected = good if outcome == "allowed" else failure(2 if ping else None)
        review = SourceReview("option.time_idl", good) if outcome == "wide" else None
        invalid = "maxTimeMS" if not ping and outcome in ("negative", "invalid") else None
        db.steps.append(Step((*WIRE, rule), {**query, "maxTimeMS": value, "$db": db.db}, expected,
                             invalid_type=invalid, review=review))
    db.check([legacy.ONE, legacy.TWO])
    plan = replace(db.finish(), name=PREFIX + command)
    if not driver:
        return plan

    result = monitored(plan, "client.time_limit")
    calls = []
    for step, call in zip(plan.steps, result.steps, strict=True):
        if step.review:
            alternate = Contains({"success": True, "events": call.expect.fields["events"],
                                  "reply": step.review.expect}, ("error",))
            call = ComparedCall.alongside(call, "client.time_idl", alternate)
        calls.append(call)
    return replace(result, steps=tuple(calls))


def histories(*, driver):
    return [history(c, driver) for c in ("ping", "find")]


def independent(plan, index):
    return index > 1
