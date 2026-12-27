"""Two interpretations of complete, short years and of explicit UTC with a Z suffix."""

from dataclasses import replace

from .calendar import Civil
from .terms import SourceReview, require


SUITE = "date-constraints"
ZONES = {"zone": "UTC", "zero": "+00:00"}
ZONE = "date.redundant_utc"
YEAR = "date.complete_short_year"
STORED = "date.assignment_twice"
CLIENT = {ZONE: "client.redundant_utc", YEAR: "client.complete_short_year", STORED: "client.assignment_twice"}


def predicate(step):
    command = step.request
    if step.command == "update":
        fields = command["updates"][0]["u"][1]["$set"]
    elif step.command == "find":
        fields = command["projection"]
    else:
        require(step.command == "aggregate", "one projected date command")
        fields = command["pipeline"][1]["$project"]
    require(list(fields) == ["result"] and list(fields["result"]) == ["$dateFromString"],
            "single projected date")
    return fields["result"]["$dateFromString"]


def readings(label):
    if label == "digits_year":
        full = {"dateString": "0201-07-04", "format": "%Y-%m-%d"}
        short = {**full, "dateString": "201-07-04"}
        return YEAR, full, short, Civil(201, 7, 4).instant()
    full = {"dateString": "2017-02-08T12:10:40.787Z"}
    repeated = {**full, "timezone": ZONES[label]}
    return ZONE, full, repeated, Civil(2017, 2, 8, 12, 10, 40, 787).instant()


def paired(plan):
    rejected = plan.steps[-2]
    target = rejected.subject
    if target.operator != "$dateFromString" or target.condition not in (*ZONES, "digits_year"):
        return plan
    seed, valid, _, read = plan.steps
    rule, original, disputed, instant = readings(target.condition)
    require(valid.command == rejected.command and predicate(valid) == original
            and predicate(rejected) == disputed and rejected.review is None, "paired date operands")
    # Under the equivalent-input reading both commands have identical
    # effects on the result field. The second counter must still advance.
    second = replace(rejected, review=SourceReview(rule, valid.expect))
    if valid.command == "update":
        cursor = read.expect.fields["cursor"]
        prior, = cursor.fields["firstBatch"]
        require(prior["result"] == instant and prior["attempt"] == 1 and read.review is None,
                "one successful assignment on the primary reading")
        after = replace(cursor, fields={**cursor.fields, "firstBatch": [dict(prior, attempt=2)]})
        alternate = replace(read.expect, fields={**read.expect.fields, "cursor": after})
        read = replace(read, review=SourceReview(STORED, alternate))
    else:
        result, = valid.expect.fields["cursor"].fields["firstBatch"]
        require(result == {"_id": 1, "result": instant}, "computed timestamp on the complete input")
    return replace(plan, steps=(seed, valid, second, read))


def selected(plan):
    review = getattr(plan.steps[-2], "review", None)
    return review is not None and review.rule in (ZONE, YEAR, CLIENT[ZONE], CLIENT[YEAR])
