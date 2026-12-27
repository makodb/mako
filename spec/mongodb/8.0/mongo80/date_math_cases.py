"""Calendar and elapsed displacement, boundary counts and anchored bins."""

from dataclasses import replace

from . import date_columns, objectid_seconds
from .aggregate_cases import run
from .array_cases import project
from .calendar import Civil
from .calendar_cases import identifiers, samples, stamps
from .client import Client
from .conversion_cases import docs
from .date_math import UNITS
from .decimal128 import parse
from .terms import Long, Millis


def move(op, unit, n=1, **options):
    return {op: {"startDate": "$v", "unit": unit, "amount": n, **options}}


def diff(unit, a="$v", b="$end", **options):
    return {"$dateDiff": {"startDate": a, "endDate": b, "unit": unit, **options}}


def floor(unit, **options):
    return {"$dateTrunc": {"date": "$v", "unit": unit, **options}}


def moves(op, **options):
    return project(**{key: move(op, key, **options) for key in UNITS})


def counts(**options):
    return project(**{key: diff(key, **options) for key in UNITS})


def bins(**options):
    return project(**{key: floor(key, **options) for key in UNITS if key != "millisecond"})


def limits():
    return docs(Civil(2020, 10, 31, 12, 10, 5).instant(), Civil(2021, 3, 31).instant(),
                Civil(2020, 2, 29, 23, 59, 59, 999).instant(), Civil(2000, 1, 31, 2, 30).instant(),
                Civil(1999, 12, 31, 23, 59, 59, 999).instant(), Millis(-1000), Millis(0))


def before_epoch():
    return docs(Millis(-1), Millis(-500), Millis(-999), Millis(-1001), Millis(-86400123))


def pairs():
    dates = [(Millis(-1), Millis(0)), (Millis(100), Millis(999)),
             (Civil(1999, 12, 31, 23, 59, 59, 999).instant(), Civil(2000, 1, 1).instant()),
             (Civil(2020, 2, 29).instant(), Civil(2021, 3, 1).instant()),
             (Civil(2020, 12, 27, 12, 1, 2).instant(), Civil(2021, 1, 3).instant())]
    return [{"_id": i, "v": a, "end": b} for i, (a, b) in enumerate(dates + [(b, a) for a, b in dates], 1)]


def since_epoch(rows):
    return [{**row, "end": Millis(0)} for row in rows]


def direct_before_epoch(op):
    name = op[1:] + "_pre_epoch"
    data = before_epoch()
    direct = run(name, data, [moves(op), moves(op, timezone="+04:45")])
    zero = run(name + "_zero", data, [project(result=move(op, "second", 0))])
    yield date_columns.compared(direct, data)
    yield date_columns.compared(zero, data)


def independent(plan, index):
    from .terms import same_pattern
    return any(2 <= index < len(p.steps) and p.name == plan.name and same_pattern(p, plan)
               for op in ("$dateAdd", "$dateSubtract") for p in direct_before_epoch(op))


def histories():
    for op, spring in (("$dateAdd", 13), ("$dateSubtract", 14)):
        name = op[1:]
        yield run(name + "_units", limits(), [moves(op), moves(op, timezone="-0530")])
        yield from direct_before_epoch(op)
        yield run(name + "_pre_epoch_millis", before_epoch(), [
            project(same=move(op, "millisecond", 0), second=move(op, "millisecond", 1000),
                    back=move(op, "millisecond", -1000), parts={"$millisecond": "$v"})])
        yield run(name + "_whole_seconds", docs(Millis(-2000), Millis(-1000), Millis(0), Millis(1)), [
            project(same=move(op, "second", 0), second=move(op, "second", 1), back=move(op, "second", -1))])
        yield run(name + "_numbers", [{"_id": i, "v": Millis(1), "n": n}
                  for i, n in enumerate((-2, Long(3), 0.0, -2.0, parse("2.000")), 1)],
                  [project(result=move(op, "minute", "$n"))])
        yield run(name + "_fraction", [{"_id": 1, "v": Millis(0), "n": parse("1.50")}],
                  [project(result=move(op, "second", n)) for n in (0.5, "$n")])
        yield run(name + "_spring", docs(Civil(2021, 3, spring, 15).instant()), [
            project(day=move(op, "day", 1, timezone="America/New_York"),
                    hours=move(op, "hour", 24, timezone="America/New_York"))])
    yield run("crossings", pairs(), [counts(), counts(timezone="+04:45"), counts(timezone="-08")])
    yield run("crossings_week", pairs(), [project(**{day: diff("week", startOfWeek=day)
              for day in ("Sunday", "mon", "WED", "Friday", "sAt")})])
    yield run("truncate", samples(), [bins(), bins(timezone="+04:45"), bins(timezone="-07")])
    yield run("truncate_early", docs(Civil(1500, 2, 28, 1, 2, 3, 4).instant(),
              Civil(1582, 10, 10).instant(), Civil(1800, 3, 1).instant()), [bins(), bins(binSize=10)])
    yield run("truncate_grouped", limits(), [bins(binSize=2), bins(binSize=Long(3)), bins(binSize=10)])
    yield run("truncate_week", samples(), [project(**{day: floor("week", startOfWeek=day, binSize=2)
              for day in ("Sunday", "mon", "TuE", "Friday", "sAt")})])
    yield run("truncate_size", docs(Millis(0)), [project(result=floor("month", binSize=k)) for k in (0, -1)])
    yield run("truncate_null", [{"_id": 1}, {"_id": 2, "v": None}], [project(date=floor("hour"))])
    yield run("truncate_null_option", [{"_id": 1, "v": Millis(123)}, {"_id": 2, "v": Millis(123), "n": None}], [
        project(start=floor("week", startOfWeek="$n"), ordinary=floor("hour", startOfWeek="$n"),
                size=floor("hour", binSize="$n"), zone=floor("day", timezone="$n"), unit=floor("$n"))])
    operations = {"add": moves("$dateAdd"), "subtract": moves("$dateSubtract"),
                  "count": counts(), "truncate": bins()}
    yield run("stamp_math", since_epoch(stamps()), list(operations.values()))
    yield run("id_math", since_epoch(identifiers(0, 0x7fffffff)), list(operations.values()))
    for name, stages in operations.items():
        yield objectid_seconds.wire("id_math_" + name, since_epoch(identifiers(0x80000000, 0xffffffff)), stages)


def clients():
    c = Client("date_math")
    c.insert(limits(), many=True)
    c.aggregate(moves("$dateAdd"), batchSize=3)
    c.aggregate(moves("$dateSubtract"), wrapped=True)
    c.aggregate(bins(binSize=2))
    yield c.finish()
    c = Client("date_boundaries")
    c.insert(pairs(), many=True)
    c.aggregate(counts(), batchSize=4)
    c.aggregate(counts(timezone="-0330"))
    yield c.finish()
    c = Client("pre_epoch")
    c.insert(before_epoch(), many=True)
    c.aggregate(project(next=move("$dateAdd", "second"), prior=move("$dateSubtract", "minute")), batchSize=3)
    h = c.finish()
    yield replace(h, steps=(h.steps[0], date_columns.cursor(h.steps[1], before_epoch())))
