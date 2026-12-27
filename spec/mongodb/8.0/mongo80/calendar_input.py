"""Distinguish incomplete dates from field width, and duplicate from conflicting zones."""

from dataclasses import replace

from . import stable_client
from .aggregate_cases import published, run
from .array_cases import project
from .calendar import Civil, offset_minutes
from .client import Client, ComparedCall
from .date_form_cases import parse
from .terms import Millis, require, same_pattern


PREFIX = "calendar_input_"
YEARS = ("1", "7", "9", "10", "20", "69", "99", "100", "201", "999", "1000", "2001")
ZONES = ("Z", "UTC", "GMT", "+00", "-00", "+0000", "-0000", "+00:00", "-00:00",
         "+04:45", "-0530", "+03")


def years(layout):
    rows = []
    for i, year in enumerate(YEARS, 1):
        def source(value):
            return layout.replace("%Y", value).replace("%m", "07").replace("%d", "04")

        rows.append({"_id": i, "raw": source(year), "full": source(year.zfill(4)),
                     "year": year, "absentDay": year.zfill(4) + "-07"})
    stages = project(raw=parse("$raw", format=layout, onError="$_id"),
                     full=parse("$full", format=layout, onError="$_id"),
                     iso=parse("$year", format="%G", onError="$_id"),
                     incomplete=parse("$absentDay", format="%Y-%m-%d", onError="$_id"))
    return rows, stages


def zoned(zone):
    rows = [{"_id": i, "utc": stamp + "Z", "plain": stamp, "zone": zone}
            for i, stamp in enumerate(("1969-12-31T23:59:59.999", "1970-01-01T00:00:00.000",
                                       "2017-02-08T12:10:40.787"), 1)]
    stages = project(raw=parse("$utc", timezone="$zone", onError="$_id"),
                     full=parse("$utc"), adjusted=parse("$plain", timezone="$zone"))
    return rows, stages


def scenarios():
    for label, layout in (("head", "%Y-%m-%d"), ("middle", "%m/%Y/%d"), ("tail", "%d %m %Y")):
        yield label, "year", years(layout), True
    for zone in ZONES:
        label = zone.replace("+", "plus").replace("-", "minus").replace(":", "_").lower()
        yield label, "zone", zoned(zone), not offset_minutes(zone)


def alternatives(primary, family):
    """Require the independent answer to agree with the literal control in every row."""
    rows = []
    for i, row in enumerate(primary, 1):
        require(row["_id"] == i and type(row["full"]) is Millis, "complete UTC control")
        if family == "year":
            text = YEARS[i - 1]
            require(row["full"] == Civil(int(text), 7, 4).instant() and row["incomplete"] == i,
                    "four-digit and incomplete controls")
            require(row["raw"] == (row["full"] if len(text) == 4 else i), "calendar width")
        else:
            require(family == "zone" and row["raw"] == i and row["adjusted"] == row["full"],
                    "redundant zero offset")
        rows.append({**row, "raw": row["full"]})
    return rows


def trial(label, family, data, compare, *, driver):
    rows, stages = data
    name = PREFIX + family + "_" + label
    anchor = "input_" + family + "_controls"
    other = "input_" + family + "_equivalent"
    if driver:
        c = Client(name)
        c.insert(rows, many=True)
        c.aggregate(stages)
        call = c.calls[-1]
        call = replace(call, rules=(*call.rules, "client." + anchor))
        if compare:
            expected = stable_client.annotate(call, None).expect
            fields = expected.fields
            alternate = alternatives(fields["rows"], family)
            call = ComparedCall.alongside(call, "client." + other, replace(expected, fields={**fields, "rows": alternate}))
        c.calls[-1] = call
        c.find({}, sort={"_id": 1})
        return c.finish()
    plan = run(name, rows, [stages])
    seed, query, read = plan.steps
    query = replace(query, rules=(*query.rules, "date." + anchor))
    plan = replace(plan, steps=(seed, query, read))
    if not compare:
        return plan
    primary = query.expect.fields["cursor"].fields["firstBatch"]
    return published(plan, "date." + other, alternatives(primary, family))


def histories():
    for args in scenarios():
        yield trial(*args, driver=False)


def clients():
    for args in scenarios():
        yield trial(*args, driver=True)


def independent(plan, index):
    if index != 2:
        return False
    candidates = stable_client.ordinary(clients()) if plan.name.startswith("driver-") else histories()
    return any(plan.name == p.name and same_pattern(plan, p) for p in candidates)
