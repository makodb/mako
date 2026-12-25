"""Named and numeric zones in date expressions, independent of timestamp suffixes."""

from dataclasses import replace

from . import calendar, date_math, operator_trials, stable_client
from .aggregate_cases import run
from .array_cases import project
from .client import Call, ClientHistory, ComparedCall
from .date_form_cases import parse
from .terms import Contains, Millis, SourceReview, fail, require, same_pattern


PREFIX = "zone_argument_"
OPS = sorted(calendar.TIME | calendar.DATES | calendar.ISO | date_math.OPS |
             {"$dateToParts", "$dateFromParts", "$dateToString", "$dateFromString"})
VALID = ("UTC", "GMT", "+00", "-00:00", "+0000", "+03", "-0530", "+04:45", "-00:37")
SOURCE = [{"_id": 1, "date": Millis(0), "next": Millis(86400000),
           "plain": "1970-01-01T00:00:00.000", "utc": "1970-01-01T00:00:00.000Z"}]


def value(op, zone):
    require(op in OPS, "date operation with a timezone")
    fields = {"date": "$date"}
    if op == "$dateFromString":
        fields = {"dateString": "$plain", "onError": "fallback"}
    elif op == "$dateToString":
        fields["format"] = "%Y-%m-%dT%H:%M:%S.%L%z"
    elif op == "$dateFromParts":
        fields = {"year": 1970, "month": 1, "day": 1}
    elif op in ("$dateAdd", "$dateSubtract"):
        fields = {"startDate": "$date", "amount": 1, "unit": "day"}
    elif op == "$dateDiff":
        fields = {"startDate": "$date", "endDate": "$next", "unit": "day"}
    elif op == "$dateTrunc":
        fields["unit"] = "day"
    return {op: {**fields, "timezone": zone}}


def stages(op, zone):
    return project(utc=parse("$utc"), result=value(op, zone))


def operands(field):
    zones = (*VALID, *calendar.BAD_ZONES, "Z")
    if not field:
        return SOURCE, zones
    # Keep UTC as a common reference for the last alias check. Each
    # invalid spelling occurs between two valid arguments in key order.
    rows = []
    for pos in range(3):
        values = {"arg0": "UTC"}
        for i, zone in enumerate(zones[1:], 1):
            if i < len(VALID):
                value = VALID[1 + (i - 1 + pos) % (len(VALID) - 1)]
            else:
                value = zone if pos == 1 else "UTC"
            values["arg" + str(i)] = value
        rows.append(dict(SOURCE[0], _id=pos + 1, zones=values))
    return rows, ["$zones.arg" + str(i) for i in range(len(zones))]


def history(op, *, driver, field=False):
    """Keep the Z-designator comparison separate from each published bad argument."""
    name = PREFIX + ("field_" if field else "") + ("c_" if driver else "w_") + op[1:]
    source, zones = operands(field)
    h = run(name, source, [stages(op, z) for z in zones])
    insert, *queries, alias, read = h.steps
    for query in queries[:len(VALID)]:
        rows = query.expect.fields["cursor"].fields["firstBatch"]
        require(len(rows) == len(source) and all(row["utc"] == Millis(0) for row in rows),
                "independent Z timestamp")
    require(all("calendar.zone_error" in q.rules for q in queries[len(VALID):]),
            "unknown argument bypasses conversion fallback")
    if op == "$dateFromString":
        require(same_pattern(alias.expect, queries[0].expect), "Z is listed explicitly for dateFromString")
        other = fail(40485)
    else:
        require("calendar.zone_error" in alias.rules, "Olson or numeric offset grammar")
        other = queries[0].expect
    alias = replace(alias, rules=(*alias.rules, "calendar.z_option"),
                    review=SourceReview("calendar.z_alternative", other))
    if field:
        def dynamic(q):
            return replace(q, rules=(*q.rules, "calendar.field_zone"))
        queries = [dynamic(q) for q in queries]
        alias = dynamic(alias)
    return replace(h, steps=(insert, *queries, alias, read))


def monitored(op, *, field=False):
    h = history(op, driver=True, field=field)
    calls = []
    for step in h.steps:
        request, started = operator_trials.simple_command(step, h.profile)

        def expectation(error, reply):
            if error:
                require(same_pattern(reply, fail(40485)), "known time zone code")
                return operator_trials.server_failure(operator_trials.failure(40485), started)
            return Contains({"events": [started], "success": True, "reply": reply}, ("error",))

        rejected = "calendar.zone_error" in step.rules
        rule = "client.z_option" if step.review else "client.zone_arguments"
        call = Call(("client.monitor", rule), step.command, request, expectation(rejected, step.expect))
        if field and step.command == "aggregate":
            call = replace(call, rules=(*call.rules, "client.field_zone"))
        if step.review:
            alternate = expectation(not rejected, step.review.expect)
            call = ComparedCall.alongside(call, "client.z_alternative", alternate)
        calls.append(call)
    return ClientHistory("driver-" + h.name.removeprefix("aggregate-"), tuple(calls))


def histories():
    for op in OPS:
        yield history(op, driver=False)
        yield history(op, driver=False, field=True)


def clients():
    for op in OPS:
        yield monitored(op)
        yield monitored(op, field=True)


def independent(plan, index):
    if not 2 <= index < len(plan.steps):
        return False
    op = "$" + plan.name.rsplit("_", 1)[-1]
    if op not in OPS:
        return False
    field = PREFIX + "field_" in plan.name
    if type(plan) is ClientHistory:
        candidate = next(stable_client.ordinary([monitored(op, field=field)]))
    else:
        candidate = history(op, driver=False, field=field)
    return same_pattern(plan, candidate)
