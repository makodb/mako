"""ObjectId time in the driver standard and the release deserialization test."""

from dataclasses import replace

from . import aggregation, stable_client
from .aggregate_cases import published, run
from .array_cases import project
from .client import Client, ComparedCall
from .terms import Millis, ObjectId, Timestamp, require, same_pattern


WIRE = "calendar.signed_seconds"
DRIVER = "client.oid_signed_seconds"
PREFIX = "objectid_seconds_"
RELEASE = bytes.fromhex("deadbeef0000000000112233")
SECONDS = (0, 1, 0x7ffffffe, 0x7fffffff, 0x80000000, 0x80000001, 0xdeadbeef, 0xfffffffe, 0xffffffff)


def as_date(identifier, *, signed):
    require(type(identifier) is ObjectId and len(identifier.data) == 12 and type(signed) is bool,
            "one ObjectId timestamp interpretation")
    return Millis(1000 * int.from_bytes(identifier.data[:4], "big", signed=signed))


def projection(data, stages):
    """Evaluate the same date functions on signed seconds. Never change the submitted BSON."""
    converted = [{**doc, "v": as_date(doc["v"], signed=True)} for doc in data]
    return aggregation.pipeline(converted, stages, set())


def wire(name, data, stages):
    plan = run(name, data, [stages])
    require("calendar.unsigned" in plan.steps[1].rules, "missing unsigned calendar requirement")
    return published(plan, WIRE, projection(data, stages))


def client(c):
    call = c.calls[-1]
    expected = stable_client.annotate(call, None).expect
    other = projection(list(c.data.values()), call.request["pipeline"])
    require(not same_pattern(expected.fields["rows"], other), "distinguishable timestamp predictions")
    primary = replace(call, rules=(*call.rules, "client.oid_unsigned"))
    comparison = replace(expected, fields={**expected.fields, "rows": other})
    c.calls[-1] = ComparedCall.alongside(primary, DRIVER, comparison)


def rows():
    data = []
    for seconds in SECONDS:
        for suffix in (bytes(8), RELEASE[4:]):
            value = ObjectId(seconds.to_bytes(4, "big") + suffix)
            data.append({"_id": len(data) + 1, "v": value, "stamp": Timestamp((seconds << 32) | 1),
                         "earlier": as_date(value, signed=True), "later": as_date(value, signed=False)})
    return data


def layouts():
    # Only the object column may differ. The driver and server both
    # treat the high 32 bits of a BSON Timestamp as unsigned seconds.
    yield "date", lambda x: {"$toDate": x}
    yield "components", lambda x: {"$dateToParts": {"date": x}}
    yield "iso", lambda x: {"$dateToString": {"date": x, "format": "%G-W%V-%u"}}
    yield "since", lambda x: {"$dateDiff": {"startDate": Millis(0), "endDate": x, "unit": "second"}}
    yield "utc", lambda x: {"$dateTrunc": {"date": x, "unit": "day"}}
    yield "offset", lambda x: {"$dateToParts": {"date": x, "timezone": "-03:30"}}


def scenarios():
    for label, formula in layouts():
        stages = project(objectTime=formula("$v"), timestampTime=formula("$stamp"),
                         signedTime=formula("$earlier"), unsignedTime=formula("$later"))
        yield PREFIX + label, rows(), stages


def histories():
    for name, data, stages in scenarios():
        yield wire(name, data, stages)


def clients():
    for name, data, stages in scenarios():
        c = Client(name)
        c.insert(data, many=True)
        c.aggregate(stages, batchSize=7)
        client(c)
        c.find({}, sort={"_id": 1})
        yield c.finish()


def independent(plan, index):
    if index != 2 or len(plan.steps) != 3 or plan.steps[-1].command != "find":
        return False
    if plan.name.startswith("driver-" + PREFIX):
        candidates = stable_client.ordinary(clients())
    elif plan.name.startswith("aggregate-" + PREFIX):
        candidates = histories()
    else:
        from . import calendar_cases, date_form_cases, date_math_cases
        groups = {"aggregate-oid_": calendar_cases, "aggregate-civil_id_": date_form_cases,
                  "aggregate-id_math_": date_math_cases}
        module = next((v for k, v in groups.items() if plan.name.startswith(k)), None)
        if module is None:
            return False
        candidates = module.histories()
    return any(plan.name == p.name and same_pattern(plan, p) for p in candidates)
