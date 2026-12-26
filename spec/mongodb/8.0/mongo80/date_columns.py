"""Apply the two signed-date readings to the original multi-column histories."""

from dataclasses import replace

from .aggregate_cases import published
from .client import ComparedCall
from .epoch_controls import targets, ZONES
from .terms import require


def columns(primary, data, projection, zone):
    """Rebuild every output, including the millisecond controls, from the source rows."""
    rows = []
    for result, doc in zip(primary, data, strict=True):
        require(result["_id"] == doc["_id"] and set(result) == {"_id", *projection}, "date columns")
        other = {"_id": doc["_id"]}
        for field, expression in projection.items():
            (op, spec), = expression.items()
            require(op in ("$dateAdd", "$dateSubtract") and spec["startDate"] == "$v"
                    and type(spec["amount"]) is int and spec.get("timezone", "UTC") == ZONES[zone],
                    "known direct date shift")
            primary_value, other[field] = targets({**doc, "delta": spec["amount"]}, op, spec["unit"], zone)
            require(result[field] == primary_value, "calendar subsecond of each direct shift")
        rows.append(other)
    return rows


def compared(plan, data):
    for index, step in enumerate(plan.steps[1:-1], 1):
        require(step.command == "aggregate" and "date.pre_epoch" in step.rules, "pre-epoch displacement")
        projection = step.request["pipeline"][-1]["$project"]
        zone = ("utc", "offset")[index - 1]
        primary = step.expect.fields["cursor"].fields["firstBatch"]
        plan = published(plan, "date.signed_columns", columns(primary, data, projection, zone), index)
    return plan


def cursor(call, rows):
    step = replace(call, rules=(*call.rules, "client.pre_epoch"))
    projection = call.request["pipeline"][-1]["$project"]
    alt = columns(step.expect.fields["rows"], rows, projection, "utc")
    result = replace(step.expect, fields={**step.expect.fields, "rows": alt})
    return ComparedCall.alongside(step, "client.signed_columns", result)
