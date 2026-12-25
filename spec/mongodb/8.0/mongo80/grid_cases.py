"""Densify mixed numeric coordinates and check the entire ordered result."""

from dataclasses import replace

from .aggregate_cases import run
from .client import Call, Client
from .decimal128 import parse
from .gap_cases import densify
from .operator_trials import failure, server_failure, simple_command
from .terms import Decimal128, DecimalResult


def cases():
    endpoints = (parse("0"), parse("10"))
    for name, points, step in (
            ("decimal", endpoints, 1.0),
            ("change", (endpoints[0], 5.0, endpoints[1]), 1.0),
            ("promote", (endpoints[0], 5.0, endpoints[1]), parse("1")),
            ("tenths_double", (parse("0"), .5, parse("1")), .1),
            ("tenths_decimal", (parse("0"), .5, parse("1")), parse(".1")),
            ("precise", (0.0, 1.0), parse(".1243568735894448377382")),
            ("thousandths", (0.0, 1.0), parse(".001")),
            ("quarters", (-.5, 0.0, 1.0), .25),
            ("mismatch", (0.0, 1.0), .1)):
        rows = [{"_id": i, "x": x} for i, x in enumerate(points, 1)]
        bounds = [parse(".1"), parse(".9")] if name == "mismatch" else "full"
        pipeline = [densify(bounds, step, keys=()), {"$sort": {"x": 1}}]
        if name == "thousandths":
            pipeline.append({"$limit": 2})
        yield name, rows, pipeline


def observe(rows):
    # The release test compares numbers. Require generated decimals
    # to preserve the BSON type and mathematical value. Input rows
    # still carry their exact BID encoding, ID and field order.
    return [{"x": DecimalResult(row["x"])} if "_id" not in row and type(row["x"]) is Decimal128 else row
            for row in rows]


def wire(name, rows, pipeline):
    h = run("grid_" + name, rows, [pipeline])
    insert, attempt, read = h.steps
    if name == "mismatch":
        predicate = failure(5876900)
    else:
        cursor = attempt.expect.fields["cursor"]
        batch = observe(cursor.fields["firstBatch"])
        cursor = replace(cursor, fields={**cursor.fields, "firstBatch": batch})
        predicate = replace(attempt.expect, fields={**attempt.expect.fields, "cursor": cursor})
    return replace(h, steps=(insert, replace(attempt, expect=predicate), read))


def histories():
    for case in cases():
        yield wire(*case)


def clients():
    for name, rows, pipeline in cases():
        c = Client("grid_" + name)
        c.insert(rows, many=True)
        if name == "mismatch":
            attempt = wire(name, rows, pipeline).steps[1]
            request = {**attempt.request, "aggregate": c.collection}
            req, started = simple_command(replace(attempt, request=request), "standalone")
            error = server_failure(attempt.expect, started)
            c.calls.append(Call(("client.monitor", "client.grid_bounds"), "aggregate", req, error))
        else:
            c.aggregate(pipeline, batchSize=8)
            call = c.calls[-1]
            ordered = observe(call.expect.fields["rows"])
            expect = replace(call.expect, fields={**call.expect.fields, "rows": ordered})
            c.calls[-1] = replace(call, rules=(*call.rules, "client.grid_fraction"), expect=expect)
        c.find({}, sort={"_id": 1})
        yield c.finish()
