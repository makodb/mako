"""Dates, ISO week boundaries, unsigned object times and logical timestamps."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .calendar import Civil, DATES, ISO, TIME
from .client import Client
from .conversion_cases import conversion, docs, forms
from .decimal128 import parse
from .terms import Long, Millis, ObjectId, Timestamp


def samples():
    return docs(Millis(-1), Millis(0), Civil(2000, 2, 29, 23, 30, 1, 234).instant(),
                Civil(1900, 3, 1).instant(), Civil(2019, 12, 30).instant(), Civil(2021, 1, 1).instant(),
                Civil(2021, 1, 3).instant(), Civil(2021, 1, 4).instant(), Civil(2023, 1, 1).instant())


def identifiers(*seconds):
    return docs(*(ObjectId(t.to_bytes(4, "big") + bytes(8)) for t in seconds))


def components(zone=None):
    arg = "$v" if zone is None else {"date": "$v", "timezone": zone}
    return project(**{op[1:]: {op: arg} for op in sorted(DATES | ISO | TIME)})


def stamps():
    return docs(*(Timestamp((seconds << 32) | inc) for seconds, inc in
                  ((0, 1), (1622731060, 1), (1622731060, 2), (2**31, 2**31), (2**32 - 1, 2**32 - 1))))


def timestamp():
    return project(seconds={"$tsSecond": "$v"}, increment={"$tsIncrement": "$v"})


def offsets():
    return [{"_id": i, "v": Millis(0), "zone": tz} for i, tz in enumerate(
        ("+04:45", "-0530", "+03", "-01", "+0000", "GMT", "-03:30"), 1)]


def histories():
    yield run("date_values", samples(), [components(), forms("$toString")])
    yield run("offsets", offsets(), [components("$zone")])
    yield run("year_offsets", samples(), [components("+05:30"), components("-0400")])
    yield run("date_numeric_input", docs(Long(-1), Long(0), Long(1100000000000), Long(-1100000000000),
                                        -1234.875, 2.5, parse("-1000.125"), parse("2000.875")),
              [forms("$toDate")])
    yield run("date_text_input", docs("2018-03-20", "2018-03-20T12:00:00Z", "2018-03-20T12:00:00+0500",
                                     "2018-03-20 11:00:06 +0500", "1969-12-31T23:59:59.999Z"),
              [forms("$toDate")])
    yield run("date_invalid", docs("Friday"), [
        project(fallback=conversion("date", onError="invalid")), project(result={"$toDate": "$v"})])
    yield run("date_absent", [{"_id": 1}, {"_id": 2, "v": None}], [forms("$toDate"), timestamp()])
    yield run("stamp_parts", stamps(), [timestamp(), forms("$toDate"), components()])
    yield run("oid_epoch", identifiers(0, 0x5ab9c3da, 0x7fffffff), [forms("$toDate"), components()])
    seconds = (0, 0x7fffffff, 0x80000000, 0xffffffff)
    yield run("unsigned_seconds_dates", docs(*(Millis(n * 1000) for n in seconds)),
              [components(), forms("$toString")])
    yield run("unsigned_seconds_stamps", docs(*(Timestamp(n << 32 | 1) for n in seconds)),
              [forms("$toDate"), components()])
    for name, when in (("boundary", 0x80000000), ("last", 0xffffffff)):
        for kind, pipeline in (("convert", forms("$toDate")), ("parts", components())):
            yield run(f"oid_{name}_{kind}", identifiers(when), [pipeline])
    yield run("bad_date_parts", docs("2018-03-20"), [project(result={op: "$v"}) for op in sorted(DATES | ISO | TIME)])
    yield run("bad_stamp", docs(Millis(0)), [project(result={op: text}) for op in ("$tsSecond", "$tsIncrement")
                                             for text in ("$v", "2018-03-20")])


def clients():
    c = Client("calendar")
    c.insert(samples(), many=True)
    c.aggregate(components(), batchSize=4)
    c.aggregate(components("-0530"), wrapped=True)
    c.aggregate(forms("$toString"), batchSize=2)
    yield c.finish()
    c = Client("clock_parts")
    c.insert(stamps(), many=True)
    c.aggregate(timestamp(), batchSize=2)
    c.aggregate(forms("$toDate"))
    yield c.finish()
    c = Client("oid_epoch")
    c.insert(identifiers(0, 0x7fffffff, 0x80000000, 0xffffffff), many=True)
    c.aggregate(forms("$toDate"), batchSize=3)
    h = c.finish()
    yield replace(h, steps=(h.steps[0], replace(h.steps[1], rules=(*h.steps[1].rules, "client.oid_unsigned"))))
