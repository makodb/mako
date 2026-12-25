"""Date inputs derived from the manual format table and 8.0 parser tests."""

from dataclasses import replace

from . import operator_trials, stable_client
from .aggregate_cases import published, run
from .array_cases import project
from .calendar import Civil, DAY
from .client import Client, ClientHistory, ComparedCall
from .conversion_cases import docs
from .date_form_cases import parse
from .date_forms import MONTHS
from .terms import Contains, Kind, Millis, Undefined, same_pattern


WEEK_LABELS = ("sunday", "incomplete_week", "incomplete_weekday")
ORDER = {"_id": 1}


def layouts(*pairs):
    return [{"_id": i, "v": text, "layout": pattern} for i, (text, pattern) in enumerate(pairs, 1)]


def cases():
    formatted = project(result=parse(format="$layout"))
    yield "literal", layouts(
        ("2000 % 02 % 29", "%Y %% %m %% %d"),
        ("Year=1999;Month=1;Day=03", "Year=%Y;Month=%m;Day=%d"),
        ("4/26/1992:+0445", "%m/%d/%Y:%z"), ("4/26/1992:+285", "%m/%d/%Y:%Z"),
        ("1970/01/01 -0330", "%Y/%m/%d %z"), ("1970/01/01 -210", "%Y/%m/%d %Z"),
        ("1969-12-31T23:59:59.999Z", "%Y-%m-%dT%H:%M:%S.%LZ")), formatted
    yield "months", layouts(*(
        (f"{name} 1 2001", "%" + code + " %d %Y")
        for month in MONTHS for name, code in ((month[:3].lower(), "b"), (month, "B")))), formatted
    yield "iso", layouts(("0001", "%G"), ("2017, Week 53", "%G, Week %V"),
                         ("2017, Day 5", "%G, Day %u"), ("53.7.2017", "%V.%u.%G"),
                         ("2020-W53-7", "%G-W%V-%u"), ("2021-W01-1", "%G-W%V-%u"),
                         ("2019-W01-1", "%G-W%V-%u")), formatted
    yield "sunday", docs("2017 01 0", "2018 00 1", "2018 01 0", "2000 00 6"), project(
        result=parse(format="%Y %U %w"))
    # Leave the day unread. A valid specifier later in the
    # layout must not turn a catchable conversion into a syntax error.
    for suffix, label in (("", "control"), (" %U", "week"), (" %w", "weekday")):
        yield "incomplete_" + label, docs("2018-01"), project(
            result=parse(format="%Y-%m-%d" + suffix, onError="$_id"))
    yield "fractions", layouts(*(
        ("2017-07-04T11:56" + sep + "02." + digits + suffix, "%Y-%m-%dT%H:%M" + sep + "%S.%L" + suffix)
        for sep, suffix in ((":", "Z"), (".", "")) for digits in ("8", "81", "813", "003"))), project(
            result=parse(format="$layout"), inferred=parse())
    suffixes = ("Z", " GMT", " GMT+00", " GMT+02:00", "+03", "+0330", "+03:30", "-05:00", " UTC",
                " CEST", " EST", " PDT", " A", " L", " P", " Z")
    yield "offsets", docs(*("2017-07-14T12:02:44.771" + suffix for suffix in suffixes)), project(result=parse())
    # Missing and explicit null options differ from omitted arguments.
    nulls = [{"_id": 1}, {"_id": 2, "v": None}, {"_id": 3, "v": Undefined()}]
    yield "null", nulls, project(
        missing=parse(onError="error", onNull="$_id"), empty=parse(onError="error"),
        zone=parse("2017-07-11T17:05:19Z", timezone="$v", onNull="null", onError="error"),
        layout=parse("2017-07-11T17:05:19Z", format="$v", onNull="null", onError="error"))
    yield "fallback", docs(5, {"year": 2018}, ["2000-01-01"], "2018-01", "2018-01-02"), project(
        missing=parse(format="%Y-%m-%d", onError="$absent"), flag=parse(format="%Y-%m-%d", onError=False),
        copy=parse(format="%Y-%m-%d", onError="$v"))
    yield "precedence", docs(5, "2018-01", "2018-01-01"), project(
        zone=parse(timezone=None, onError="error"), layout=parse(format="$absent", onError="error"))


def ordinal():
    rows = docs("2017-001", "2017-302", "2020-059", "2020-060", "2020-365")
    plan = run("parse_ordinal", rows, [project(result=parse(format="%Y-%j"))])
    public = []
    for row in rows:
        year, day = map(int, row["v"].split("-"))
        start = Civil(year, 1, 1).instant().value
        public.append({"_id": row["_id"], "result": Millis(start + (day - 1) * DAY)})
    return published(plan, "date.ordinal_public", public)


def histories():
    yield ordinal()
    for label, rows, pipeline in cases():
        h = run("parse_" + label, rows, [pipeline])
        if label in WEEK_LABELS:
            insert, query, read = h.steps
            query = replace(query, rules=(*query.rules, "date.week_layout"))
            h = published(replace(h, steps=(insert, query, read)), "date.week_invalid",
                          operator_trials.failure(18536))
        yield h


def clients():
    for label, rows, pipeline in cases():
        client = Client("date_input_" + label)
        client.insert(rows, many=True)
        batch = {"months": 5, "offsets": 3, "iso": 2}.get(label)
        client.aggregate(pipeline, **({"batchSize": batch} if batch else {}))
        if label in WEEK_LABELS:
            query = client.calls[-1]
            primary = replace(query, rules=(*query.rules, "client.week_layout"))
            # The cursor error and its raw server reply must agree.
            error = Contains({"domain": "server", "code": 18536, "message": Kind.NONEMPTY})
            failure = Contains({"events": query.expect.fields["events"], "success": False, "rows": [],
                                "error": error, "errorReply": operator_trials.failure(18536)})
            client.calls[-1] = ComparedCall.alongside(primary, "client.week_invalid", failure)
            client.find({}, sort=ORDER)
        elif label == "incomplete_control":
            client.find({}, sort=ORDER)
        yield client.finish()


def independent(plan, index):
    """Only the complete registered syntax comparisons have an independent final read."""
    if index != 2 or len(plan.steps) != 3 or plan.steps[-1].command != "find":
        return False
    driver = type(plan) is ClientHistory
    prefix = "driver-date_input_" if driver else "aggregate-parse_"
    if plan.name not in (prefix + label for label in WEEK_LABELS):
        return False
    plans = stable_client.ordinary(clients()) if driver else histories()
    return any(other.name == plan.name and same_pattern(plan, other) for other in plans)
