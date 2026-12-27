"""Evaluate each ordinary projection expression on update and removal images."""

from dataclasses import replace

from . import find_expressions
from .atomic_client import AtomicClient
from .model import Model
from .terms import require


PREFIX = "computed_image_expr_"
RULE = "atomic.expression"
CLIENT = "client.atomic_expression"


def history(symbol, rows, fields, *, driver):
    name = PREFIX + symbol[1:]
    model = AtomicClient(name) if driver else Model(name, name)
    row, = rows
    require("imageTag" not in row and "reported" not in fields, "fresh image marker")
    query = {"_id": row["_id"]}
    projection = {**fields, "reported": "$imageTag"}
    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": name, "documents": rows})

    # The first image lacks the marker. The next two must report the second value.
    for marker in (1, 2, None):
        change = {"update": {"$set": {"imageTag": marker}}} if marker else {}
        if driver:
            method = "findOneAndUpdate" if marker else "findOneAndDelete"
            options = {"filter": query, "projection": projection, **change}
            if marker == 2:
                options["returnDocument"] = "After"
            call = model.modify(method, options)
            require(call.expect.fields["success"], "successful expression projection")
            model.calls[-1] = replace(call, rules=(*call.rules, CLIENT))
            model.find({}, sort={"_id": 1})
        else:
            request = {"findAndModify": name, "query": query, "fields": projection, **change}
            if marker == 2:
                request["new"] = True
            elif marker is None:
                request["remove"] = True
            model.issue(request)
            step = model.steps[-1]
            require("project.value" in step.rules, "computed image")
            model.steps[-1] = replace(step, rules=(*step.rules, RULE))
            model.issue({"find": name, "sort": {"_id": 1}})
    return model.finish()


def histories():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=False)


def clients():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=True)
