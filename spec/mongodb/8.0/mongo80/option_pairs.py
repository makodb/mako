"""Single-option controls using isolated collections on the wire and C paths."""

from copy import deepcopy
from dataclasses import replace

from . import fields
from .client import Call, ClientHistory
from .model import Model
from .operator_trials import WIRE, failure, server_failure, simple_command
from .terms import Binary, Contains, Long, Number, Step, ok, require


SUITE = "read-option-types"
READS = ("find", "aggregate", "count", "distinct")
ROWS = [{"_id": 1, "k": 9}, {"_id": 4, "k": 9}]
BASE = {"collation": {"locale": "simple"}, "hint": "_id_", "maxTimeMS": 30000,
        "readConcern": {"level": "local"}}
FIND = {"filter": {"_id": 1}, "sort": {"_id": 1}, "projection": {"k": 0}, "skip": 1, "limit": 1,
        "batchSize": 3, "singleBatch": True, "min": {"_id": 4}, "max": {"_id": 4}, "returnKey": False,
        "showRecordId": False, "tailable": False, "awaitData": False, "noCursorTimeout": False,
        "allowPartialResults": False, "allowDiskUse": True, "let": {"selected": 1}}
AGGREGATE = {"explain": False, "allowDiskUse": True, "bypassDocumentValidation": False,
             "cursor": {"batchSize": 3}, "writeConcern": {"w": 1}, "let": {"selected": 1}}
COUNT = {"query": {"_id": 1}, "limit": 1, "skip": 1}
DISTINCT = {"key": "k", "query": {"_id": 1}}


def options():
    for command, fields in zip(READS, (FIND, AGGREGATE, COUNT, DISTINCT), strict=True):
        for path, value in {**BASE, **fields}.items():
            yield command, path, value
        if command == "aggregate":
            yield command, "pipeline", [{"$match": {"_id": 1}}]
        yield command, "comment", "reader"


def cursor(collection, documents):
    return ok(cursor=Contains({"id": Long(0), "ns": "contract." + collection, "firstBatch": documents}))


def control(command, path, value, collection, destination):
    """The query selects a unique row unless an explicit order fixes the result."""
    body = {command: collection}
    if command == "find":
        if path in ("min", "max"):
            body["hint"] = "_id_"
        elif path in ("skip", "sort", "limit"):
            body["sort"] = {"_id": 1}
        else:
            body["filter"] = {"_id": 1}
        selected = (ROWS[1:] if path in ("min", "skip") else ROWS if path == "sort" else ROWS[:1])
        if path == "projection":
            selected = [{"_id": row["_id"]} for row in selected]
        reply = cursor(collection, selected)
    elif command == "aggregate":
        stages = [{"$match": {"_id": 1}}]
        if destination:
            stages.append({"$merge": {"into": destination, "whenMatched": "replace", "whenNotMatched": "insert"}})
        body.update(pipeline=stages, cursor={})
        reply = cursor(collection, [] if destination else ROWS[:1])
    elif command == "count":
        if path not in ("limit", "skip"):
            body["query"] = {"_id": 1}
        reply = ok(n=Number(1, True))
    else:
        require(command == "distinct", "read option")
        body.update(key="k", query={"_id": 1})
        reply = ok(values=[9])
    body[path] = value
    return Step((*WIRE, "option." + command.lower()), {**body, "$db": "contract"}, reply)


def malformed(request, path, replacement=Binary(b"wrong")):
    """Change one leaf, even for an operation or namespace in an array."""
    copy = deepcopy(request)
    row = copy
    for key in path.split(".")[:-1]:
        row = row[key[:-2]][0] if key.endswith("[]") else row[key]
    key = path.split(".")[-1]
    require(key in row and len(fields.values(request, path)) == 1, "exactly one option")
    row[key] = replacement
    return copy


def rejection(rules, request, path, rule):
    return Step((*rules, rule), malformed(request, path), failure(None), invalid_type=path)


def history(command, path, value, *, driver):
    name = "read_type_" + command + "_" + path
    collection = ("c_" if driver else "w_") + name
    m = Model(name, collection)
    m.issue({"insert": collection, "documents": ROWS})
    destination = collection + "_out" if command == "aggregate" and path in (
        "writeConcern", "bypassDocumentValidation") else None
    valid = control(command, path, value, collection, destination)
    if path == "comment":
        # Any BSON type is permitted. A document is a second positive control.
        m.steps.append(replace(valid, rules=(*WIRE, "option.comment"),
                               request={**valid.request, path: {"source": 1, "tags": ["x", False]}}))
    else:
        m.steps.append(rejection(valid.rules, valid.request, path, "option.type"))
    if destination:
        read = Step((*WIRE, "option.output"), {"find": destination, "$db": "contract"}, cursor(destination, []))
        m.steps.append(read)
    m.steps.append(valid)
    if destination:
        m.steps.append(replace(read, expect=cursor(destination, ROWS[:1])))
    m.issue({"find": collection, "sort": {"_id": 1}})
    return m.finish()


def monitored(plan, rule="client.option_pair"):
    """Each reply is checked with the same predicate used on the wire."""
    calls = []
    bound_code = False
    for step in plan.steps:
        request, event = simple_command(step, plan.profile)
        monitor = "client.monitor"
        if step.command in ("createUser", "updateUser"):
            event = {**event, "command": {}}
            monitor = "client.identity_redaction"
        extra = ("client.option_direct",) if plan.profile == "replica" else ()
        if step.expect.fields["ok"] == Number(0):
            # Several rejections in the same history may have different codes.
            binding = "constraintCode" + (str(len(calls) + 1) if bound_code else "")
            result = server_failure(step.expect, event, binding=binding)
            bound_code |= type(step.expect.fields["code"]) is not int
        else:
            result = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
        calls.append(Call((monitor, rule, *extra), step.command, request, result))
    return ClientHistory("driver-" + plan.name, tuple(calls), profile=plan.profile)


def histories(*, driver):
    for args in options():
        wire = history(*args, driver=driver)
        yield monitored(wire) if driver else wire
