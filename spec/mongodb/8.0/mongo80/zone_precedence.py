"""Separate date parsing fallbacks from validation of the one-letter zone argument."""

from dataclasses import replace

from . import calendar_input, operator_trials, stable_client
from .aggregate_cases import published, run
from .array_cases import project
from .client import Client, ComparedCall
from .date_form_cases import parse
from .terms import Contains, Kind, same_pattern


PREFIX = "zone_precedence_"


def cases():
    rows, combined = calendar_input.zoned("Z")
    yield "combined", rows, combined
    for mode, zone in (("field", "$zone"), ("literal", "Z")):
        values = (
            ("duplicate", parse("$utc", timezone=zone, onError="$_id")),
            ("plain", parse("$plain", timezone=zone)),
            ("incomplete", parse("2017-07", format="%Y-%m-%d", timezone=zone, onError="$_id")),
            ("missing", parse("$missing", timezone=zone, onNull="$_id")),
            ("null", parse(None, timezone=zone, onNull="$_id")),
        )
        for name, expr in values:
            yield mode + "_" + name, rows, project(result=expr)


def histories():
    for label, data, stages in cases():
        plan = run(PREFIX + label, data, [stages])
        seed, query, read = plan.steps
        query = replace(query, rules=(*query.rules, "date.zone_precedence"))
        yield published(replace(plan, steps=(seed, query, read)), "date.unknown_zone_first",
                        operator_trials.failure(40485))


def clients():
    for label, data, stages in cases():
        c = Client(PREFIX + label)
        c.insert(data, many=True)
        c.aggregate(stages)
        query = c.calls[-1]
        primary = replace(query, rules=(*query.rules, "client.zone_precedence"))
        error = Contains({"domain": "server", "code": 40485, "message": Kind.NONEMPTY})
        failure = Contains({"events": query.expect.fields["events"], "success": False, "rows": [],
                            "error": error, "errorReply": operator_trials.failure(40485)})
        c.calls[-1] = ComparedCall.alongside(primary, "client.unknown_zone_first", failure)
        c.find({}, sort={"_id": 1})
        yield c.finish()


def independent(plan, index):
    if index != 2:
        return False
    candidates = stable_client.ordinary(clients()) if plan.name.startswith("driver-") else histories()
    return any(plan.name == p.name and same_pattern(plan, p) for p in candidates)
