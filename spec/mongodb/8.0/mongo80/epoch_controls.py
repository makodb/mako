"""Calendar shifts and two decompositions of signed Unix milliseconds."""

from dataclasses import replace

from . import date_math, stable_client
from .aggregate_cases import published, run
from .array_cases import project
from .client import Client, ComparedCall
from .terms import Millis, require


PREFIX = "epoch_parts_"
WIRE = "date.parts_shift"
DRIVER = "client.parts_shift"
OPS = ("$dateAdd", "$dateSubtract")
ZONES = {"utc": "UTC", "offset": "+04:45"}
# Include the pre-epoch release example, a day boundary and either
# side of two aligned seconds. Keep results below the initial batch.
TIMES = (-123456789, -86400123, -2000, -1001, -1000, -999, -500, -1, 0, 1, 500, 999, 1000, 1001)


def rows():
    return [{"_id": i, "v": Millis(ms), "delta": n}
            for i, (n, ms) in enumerate(((n, ms) for n in (-1, 0, 1) for ms in TIMES), 1)]


def components():
    return {"instant": {"$toLong": "$v"},
            "start": {"$dateTrunc": {"date": "$v", "unit": "second"}},
            "part": {"$millisecond": "$v"},
            "signed": {"$mod": [{"$toLong": "$v"}, 1000]}}


def arguments():
    for op in OPS:
        for unit in date_math.UNITS:
            for zone in ZONES:
                yield op, unit, zone


def name(op, unit, zone):
    return PREFIX + "_".join((op[1:], unit, zone))


def pipeline(op, unit, zone):
    require(op in OPS and unit in date_math.UNITS and zone in ZONES, "bounded calendar shift")
    spec = {"unit": unit, "amount": "$delta", "timezone": ZONES[zone]}
    direct = {op: {"startDate": "$v", **spec}}
    if unit == "millisecond":
        return project(direct=direct, elapsed={"$add": ["$v", {"$multiply": ["$delta", 1 if op == OPS[0] else -1]}]})
    parts = components()
    base = {op: {"startDate": parts["start"], **spec}}
    return project(direct=direct, aligned=base, calendar={"$add": [base, parts["part"]]},
                   remainder={"$add": [base, parts["signed"]]})


def targets(doc, op, unit, zone):
    """Displace whole seconds first, then apply each independent remainder rule."""
    t = doc["v"].value
    amount = doc["delta"] if op == OPS[0] else -doc["delta"]
    if unit == "millisecond":
        return Millis(t + amount), Millis(t + amount)
    seconds, fraction = divmod(t, 1000)
    start = date_math.shift(seconds * 1000, unit, amount, ZONES[zone], set()).value
    signed = -(abs(t) % 1000) if t < 0 else t % 1000
    return Millis(start + fraction), Millis(start + signed)


def alternatives(results, data, op, unit, zone):
    """Both predicates check the aligned shift and both explicit reconstructions."""
    other = []
    for row, doc in zip(results, data, strict=True):
        primary, second = targets(doc, op, unit, zone)
        require(row["_id"] == doc["_id"] and row["direct"] == primary, "direct shift")
        require(row["calendar"] == primary and row["remainder"] == second, "component arithmetic")
        other.append({**row, "direct": second})
    return other


def trial(args, *, driver):
    data = rows()
    label = name(*args) if args else PREFIX + "components"
    stages = pipeline(*args) if args else project(**components())
    compared = args and args[1] != "millisecond"
    if driver:
        c = Client(label)
        c.insert(data, many=True)
        c.aggregate(stages)
        step = c.calls[-1]
        step = replace(step, rules=(*step.rules, DRIVER))
        if compared:
            expected = stable_client.annotate(step, None).expect
            fields = expected.fields
            other = alternatives(fields["rows"], data, *args)
            step = ComparedCall.alongside(step, "client.signed_shift",
                                         replace(expected, fields={**fields, "rows": other}))
        c.calls[-1] = step
        c.find({}, sort={"_id": 1})
        return c.finish()
    plan = run(label, data, [stages])
    seed, step, read = plan.steps
    step = replace(step, rules=(*step.rules, WIRE))
    plan = replace(plan, steps=(seed, step, read))
    if not compared:
        return plan
    primary = step.expect.fields["cursor"].fields["firstBatch"]
    return published(plan, "date.signed_shift", alternatives(primary, data, *args))


def independent(plan, index):
    from .terms import same_pattern
    if index != 2:
        return False
    driver = plan.name.startswith("driver-")
    base = plan.name.removeprefix("driver-").removeprefix("aggregate-")
    for args in (None, *arguments()):
        if (name(*args) if args else PREFIX + "components") == base:
            p = trial(args, driver=driver)
            candidate = next(stable_client.ordinary([p])) if driver else p
            return same_pattern(plan, candidate)
    return False


def histories():
    for args in (None, *arguments()):
        yield trial(args, driver=False)


def clients():
    for args in (None, *arguments()):
        yield trial(args, driver=True)
