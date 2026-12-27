"""Published full and explicit grids, calendar increments and units on the wrong axis."""

from dataclasses import replace

from . import stable_client
from .aggregate_cases import run
from .calendar import Civil
from .client import Client
from .date_math import MONTHS, WIDTH
from .gap_cases import densify
from .operator_trials import failure
from .option_pairs import monitored
from .terms import Millis, require


SUITE = "calendar-grids"
UNITS = (None, "millisecond", "second", "day", "month", "quarter", "year")
STEPS = (1, 2, 3, 4, 5, 7)


def advance(unit, n):
    if unit is None:
        return n
    if unit in MONTHS:
        y, m = divmod(MONTHS[unit] * n, 12)
        return Civil(2021 + y, m + 1, 1).instant()
    return Millis(Civil(2021, 1, 1).instant().value + WIDTH[unit] * n)


def groups():
    yield "empty", (), ((0, 10),)
    yield "ends", (0, 30), ((10, 25),)
    yield "odd", range(2, 11, 2), ((1, 12), (1, 11), (1, 10))
    yield "negative", range(-20, -1, 2), ((-10, -1), (-10, 0), (-10, -2))
    yield "past", range(0, 10, 3), ((5, 15),)
    yield "before", range(20, 30, 2), ((10, 25), (10, 35))
    yield "edge", (0, 10), (None,)
    yield "prior", range(-10, -1, 2), (None,)
    for label, stop, bounds in (("mixed", 25, (10, 20)), ("sparse", 30, (10, 25)),
                                ("short", 10, None), ("null", 25, None)):
        offsets = [i for i in range(stop) if i % 3 == 0 or i % 7 == 0]
        yield label, offsets, (bounds,)


def cases():
    for unit in UNITS:
        for label, offsets, choices in groups():
            rows = [{"_id": i, "val": advance(unit, n)} for i, n in enumerate(offsets, 1)]
            if label in ("null", "sparse"):
                rows += [{"_id": 98, "val": None}, {"_id": 99, "val": None}, {"_id": 100, "blah": advance(unit, 0)}]
            stages = []
            prefix = [] if rows else [{"$match": {"_id": -1}}]
            for bounds in choices:
                edges = "full" if bounds is None else [advance(unit, n) for n in bounds]
                for step in STEPS:
                    stage = densify(edges, step, unit=unit, keys=(), field="val")
                    stages.append([*prefix, stage])
            yield (unit or "number") + "_" + label, rows or [{"_id": 1}], stages

    start = Civil(2022, 10, 31, 23).instant()
    end = Civil(2022, 11, 30, 23).instant()
    yield "month_end", [{"_id": 1, "date": Civil(2022, 10, 29, 23).instant()}], [
        [densify([start, end], unit="month", field="date", keys=())]]
    for unit, first, last in (
            ("month", Civil(2024, 1, 31), Civil(2024, 5, 1)),
            ("quarter", Civil(2023, 11, 30), Civil(2024, 9, 1)),
            ("year", Civil(2024, 2, 29), Civil(2028, 3, 1))):
        limits = [first.instant(), last.instant()]
        yield "clamp_" + unit, [{"_id": 1, "val": limits[0]}], [[densify(limits, unit=unit, field="val", keys=())]]
    yield "single", [{"_id": 1, "val": 1, "orig": True}], [[densify("full", 2, field="val", keys=())]]

    # Keep the partition key and original identities. Break ties on the partition key.
    bounds = [Civil(2023, 9, day).instant() for day in (13, 16)]
    original = [(1, day, 0, 0) for day in (12, 13, 14, 15)]
    for label, data, limits, keys in (
            ("on", original, bounds, ("key",)),
            ("between", [*original, (2, 13, 0, 10)], bounds, ()),
            ("both", [*original, (2, 12, 4, 0), (2, 15, 18, 0)], "full", ("key",)),
            ("occupied", original[1:], "full", ("key",))):
        rows = [{"_id": i, "key": k, "time": Civil(2023, 9, day, h, 0, s).instant(), "orig": True}
                for i, (k, day, h, s) in enumerate(data, 1)]
        yield label, rows, [[densify(limits, 6, unit="hour", field="time", keys=keys), {"$sort": {"time": 1, "key": 1}}]]


def mismatched():
    dates = [Civil(2021, 1, d).instant() for d in (1, 3, 5)]
    for name, values, units in (("numbers", [1, 3, 5], ("day",)), ("dates", dates, (None,)),
                                ("number_first", [1, *dates], (None, "day")),
                                ("date_first", [*dates[:2], 1, dates[-1]], (None, "day"))):
        rows = [{"_id": i, "val": v} for i, v in enumerate(values, 1)]
        yield name, rows, [[densify("full", unit=u, field="val", keys=())] for u in units]


def histories(*, driver):
    for name, data, stages in cases():
        label = "axis_" + name
        if not driver:
            yield run(label, data, stages)
            continue
        c = Client(label)
        c.insert(data, many=True)
        for pipe in stages:
            c.aggregate(pipe)
            call = c.calls[-1]
            c.calls[-1] = replace(call, rules=(*call.rules, "client.calendar_grid"))
        c.find({}, sort={"_id": 1})
        yield next(stable_client.ordinary([c.finish()]))
    for name, data, stages in mismatched():
        label = "axis_error_" + ("c_" if driver else "w_") + name
        plan = run(label, data, stages)
        middle = plan.steps[1:-1]
        require(all("gaps.axis" in s.rules for s in middle), "wrong unit or mixed coordinate type")
        errors = tuple(replace(s, rules=(*s.rules, "gaps.axis_code"), expect=failure(6053600)) for s in middle)
        plan = replace(plan, steps=(plan.steps[0], *errors, plan.steps[-1]))
        if driver:
            yield next(stable_client.ordinary([monitored(plan, "client.grid_error")]))
        else:
            yield plan
