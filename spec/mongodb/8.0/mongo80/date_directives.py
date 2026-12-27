"""Check the two manual format tables independently in literal and field layouts."""

from dataclasses import replace

from . import date_forms, date_parser, operator_trials, stable_client
from .aggregate_cases import run
from .calendar import Civil
from .client import Call, ClientHistory, ComparedCall
from .date_form_cases import parse
from .terms import Contains, SourceReview, fail, require, same_pattern


PREFIX = "date_directives_"
CODES = "bBdGHjLmMSuUVwYzZ%"
INVALID = {"%x": 18536, "%": 18535, "%%%": 18535, "prefix%": 18535}
SUNDAY = {"U", "w"}
OPS = ("output", "incomplete", "complete")


def example(code):
    """One complete calendar, ordinal or week date exercising this field."""
    if code in SUNDAY:
        return "2017 01 0", "%Y %U %w"
    if code in "GVu":
        return "2016 52 7", "%G %V %u"
    if code == "j":
        return "2017-302", "%Y-%j"
    if code in "bB":
        month = "jan" if code == "b" else "January"
        return "2017 " + month + " 01", "%Y %" + code + " %d"
    base, layout = "2017-01-01", "%Y-%m-%d"
    if code in "HMSL":
        return base + " 02:03:04.005", layout + " %H:%M:%S.%L"
    if code in "zZ":
        return base + (" +0445" if code == "z" else " +285"), layout + " %" + code
    if code == "%":
        return base + "%", layout + "%%"
    require(code in "Ydm", "calendar field")
    return base, layout


def documents():
    require(set(CODES) == date_parser.WIDTHS.keys() | set("bBzZ%")
            == date_forms.PARTS.keys() | set("bBzZ%"), "two independent date tables")
    for i, code in enumerate(CODES):
        text, fmt = example(code)
        yield {"_id": i, "date": Civil(2017, 1, 1, 2, 3, 4, 5).instant(),
               "token": "%" + code, "pattern": "date %" + code, "complete": fmt, "input": text}
    for i, fmt in enumerate(INVALID, len(CODES)):
        yield {"_id": i, "date": Civil(2017, 1, 1).instant(), "token": fmt, "pattern": fmt}


def pipeline(row, op, dynamic):
    def field(key):
        return "$" + key if dynamic else row[key]

    if op == "output":
        result = {"$dateToString": {"date": "$date", "format": field("token"), "timezone": "+04:45"}}
    elif op == "incomplete":
        # The leading literal cannot match. Recognition of the token
        # is checked independently of its required input digits.
        result = parse("unmatched", format=field("pattern"), onError="$_id")
    else:
        require(op == "complete", "recognized date direction")
        result = parse("$input", format=field("complete"), onError="$_id")
    return [{"$match": {"_id": row["_id"]}}, {"$project": {"result": result}}]


def history(op, dynamic, *, driver):
    label = PREFIX + ("c_" if driver else "w_") + op + ("_field" if dynamic else "_literal")
    rows = list(documents())
    data = rows[:len(CODES)] if op == "complete" else rows
    h = run(label, data, [pipeline(r, op, dynamic) for r in data])
    insert, *body, read = h.steps
    steps = []
    for row, q in zip(data, body, strict=True):
        token = row["token"]
        if token in INVALID:
            require(same_pattern(q.expect, fail(INVALID[token])), "layout failure must escape conversion fallback")
        else:
            result, = q.expect.fields["cursor"].fields["firstBatch"]
            if op == "incomplete":
                require(result["result"] == row["_id"], "literal mismatch fallback")
            elif op == "complete":
                require(result["result"] != row["_id"], "complete specimen")
        step = replace(q, rules=(*q.rules, "date.directives"))
        if token in ("%U", "%w") and op != "output":
            step = replace(step, review=SourceReview("date.sunday_syntax", fail(18536)))
        steps.append(step)
    return replace(h, steps=(insert, *steps, read))


def monitored(op, dynamic):
    h = history(op, dynamic, driver=True)
    calls = []
    for step in h.steps:
        req, started = operator_trials.simple_command(step, h.profile)

        def failure(code):
            return operator_trials.server_failure(operator_trials.failure(code), started)

        if step.expect.fields["ok"].value == 0:
            expect = failure(step.expect.fields["code"].value)
        else:
            expect = Contains({"events": [started], "success": True, "reply": step.expect}, ("error",))
        call = Call(("client.monitor", "client.directives"), step.command, req, expect)
        if step.review:
            call = ComparedCall.alongside(call, "client.sunday_syntax", failure(18536))
        calls.append(call)
    return ClientHistory("driver-" + h.name.removeprefix("aggregate-"), tuple(calls))


def histories():
    for op in OPS:
        for dynamic in (False, True):
            yield history(op, dynamic, driver=False)


def clients():
    for op in OPS:
        for dynamic in (False, True):
            yield monitored(op, dynamic)


def independent(plan, index):
    if not 2 <= index < len(plan.steps):
        return False
    op, mode = plan.name.split("_")[-2:]
    if op not in OPS or mode not in ("literal", "field"):
        return False
    dynamic = mode == "field"
    if type(plan) is ClientHistory:
        return same_pattern(plan, next(stable_client.ordinary([monitored(op, dynamic)])))
    return same_pattern(plan, history(op, dynamic, driver=False))
