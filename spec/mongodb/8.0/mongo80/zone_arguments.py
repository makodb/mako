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


def history(op, *, driver):
    """Keep the Z-designator comparison separate from each published bad argument."""
    name = PREFIX + ("c_" if driver else "w_") + op[1:]
    plans = [stages(op, z) for z in (*VALID, *calendar.BAD_ZONES, "Z")]
    h = run(name, SOURCE, plans)
    insert, *queries, alias, read = h.steps
    for query in queries[:len(VALID)]:
        require(query.expect.fields["cursor"].fields["firstBatch"][0]["utc"] == Millis(0),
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
    return replace(h, steps=(insert, *queries, alias, read))


def monitored(op):
    h = history(op, driver=True)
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
        if step.review:
            alternate = expectation(not rejected, step.review.expect)
            call = ComparedCall.alongside(call, "client.z_alternative", alternate)
        calls.append(call)
    return ClientHistory("driver-" + h.name.removeprefix("aggregate-"), tuple(calls))


def histories():
    for op in OPS:
        yield history(op, driver=False)


def clients():
    for op in OPS:
        yield monitored(op)


def independent(plan, index):
    if not 2 <= index < len(plan.steps):
        return False
    op = "$" + plan.name.rsplit("_", 1)[-1]
    if op not in OPS:
        return False
    candidate = next(stable_client.ordinary([monitored(op)])) if type(plan) is ClientHistory else history(op, driver=False)
    return same_pattern(plan, candidate)
