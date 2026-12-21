"""Date arithmetic by local calendar displacement and signed boundary counts."""

from dataclasses import replace
from math import isfinite

from . import calendar as cal
from .conversions import decimal_ratio
from .query import fields
from .terms import Decimal128, Long, Millis, Number, require


OPS = {"$dateAdd", "$dateSubtract", "$dateDiff", "$dateTrunc"}
MONTHS = {"year": 12, "quarter": 3, "month": 1}
WIDTH = {"week": 7 * cal.DAY, "day": cal.DAY, "hour": 3600000,
         "minute": 60000, "second": 1000, "millisecond": 1}
UNITS = (*MONTHS, *WIDTH)
DAYS = "monday tuesday wednesday thursday friday saturday sunday".split()
ANCHOR = cal.Civil(2000, 1, 1).instant().value


def count(value):
    from .expressions import ExpressionFailure

    if type(value) is Decimal128:
        numerator, denominator = decimal_ratio(value)
        value, remainder = divmod(numerator, denominator)
        if remainder:
            raise ExpressionFailure("date.amount")
    elif type(value) is float:
        require(isfinite(value), "finite amount")
        if not value.is_integer():
            raise ExpressionFailure("date.amount")
        value = int(value)
    require(type(value) in (int, Long) and abs(value) <= 10000, "bounded date amount")
    return int(value)


def weekday(name):
    require(type(name) is str and name.isascii(), "weekday text")
    for n, day in enumerate(DAYS):
        if name.lower() in (day, day[:3]):
            return n
    require(False, "weekday name")


def ny_offset(ms, local):
    # Only the two sides in the manual. Never infer the transition instant.
    t = cal.civil(ms)
    require((t.year, t.month) == (2021, 3) and t.day in (13, 14)
            and t.hour in ((10, 11) if local else (14, 15, 16)), "New York spring example")
    return -300 if t.day == 13 else -240


def shift(ms, unit, n, zone, rules):
    if zone == "America/New_York":
        offset = ny_offset(ms, False)
        require((unit, abs(n)) in (("day", 1), ("hour", 24)), "one day or 24 hours")
        rules.add("date.spring")
    else:
        offset = cal.offset_minutes(zone)
    if unit in MONTHS:
        rules.add("date.clamp")
        local = cal.civil(ms, offset)
        advance, index = divmod(local.month - 1 + n * MONTHS[unit], 12)
        year = local.year + advance
        day = min(local.day, cal.months(year)[index])
        return replace(local, year=year, month=index + 1, day=day).instant(offset)
    require(unit in WIDTH, "a date displacement")
    moved = ms + WIDTH[unit] * n
    if zone == "America/New_York":
        if unit == "day":
            wall = moved + offset * 60000
            return Millis(wall - ny_offset(wall, True) * 60000)
        ny_offset(moved, False)
    cal.civil(moved)
    return Millis(moved)


def origin(unit, start):
    if unit == "week":
        # 2000-01-01 was Saturday. The first start day on or after it anchors week bins.
        return ANCHOR + (start - 5) % 7 * cal.DAY
    return ANCHOR


def index(local_ms, unit, start):
    if unit in MONTHS:
        date = cal.civil(local_ms)
        return ((date.year - 2000) * 12 + date.month - 1) // MONTHS[unit]
    require(unit in WIDTH, "date boundary unit")
    return (local_ms - origin(unit, start)) // WIDTH[unit]


def lower(ms, unit, start, size, offset):
    require(size == 1 or offset == 0, "multi-unit bins in UTC")
    lower_index = index(ms + offset * 60000, unit, start) // size * size
    if unit in MONTHS:
        y, m = divmod(lower_index * MONTHS[unit], 12)
        return cal.Civil(2000 + y, m + 1, 1).instant(offset)
    return Millis(origin(unit, start) + lower_index * WIDTH[unit] - offset * 60000)


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if op in ("$dateAdd", "$dateSubtract"):
        fields(arg, ["startDate", "unit", "amount"], ["timezone"])
        ms = cal.instant(evaluate(arg["startDate"]), rules)
        unit = evaluate(arg["unit"])
        require(unit in UNITS, "known unit")
        rules.add("date.amount")
        n = count(evaluate(arg["amount"]))
        if ms < 0 and ms % 1000 and unit != "millisecond":
            rules.add("date.pre_epoch")
        return shift(ms, unit, n if op == "$dateAdd" else -n, evaluate(arg.get("timezone", "UTC")), rules)
    if op == "$dateDiff":
        fields(arg, ["startDate", "endDate", "unit"], ["timezone", "startOfWeek"])
    else:
        require(op == "$dateTrunc", "date truncation")
        fields(arg, ["date", "unit"], ["binSize", "timezone", "startOfWeek"])
    values = {k: evaluate(v) for k, v in arg.items()}
    unit = values["unit"]
    if op == "$dateTrunc" and any((v is MISSING or v is None) for k, v in values.items()
                                 if k != "startOfWeek" or unit == "week"):
        rules.add("date.null_bin")
        return None
    require(unit in UNITS, "known unit")
    offset = cal.offset_minutes(values.get("timezone", "UTC"))
    start = 6
    if unit == "week":
        rules.add("date.week")
        start = weekday(values.get("startOfWeek", "Sunday"))
    if op == "$dateDiff":
        def boundary(name):
            return index(cal.instant(values[name], rules) + offset * 60000, unit, start)
        return Number(boundary("endDate") - boundary("startDate"), integral=True)
    require(unit != "millisecond", "listed truncation unit")
    rules.add("date.size")
    size = values.get("binSize", 1)
    require(type(size) in (int, Long) and abs(size) <= 1000, "bounded integer bin size")
    if size <= 0:
        raise ExpressionFailure("date.size")
    return lower(cal.instant(values["date"], rules), unit, start, int(size), offset)
