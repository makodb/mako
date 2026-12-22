"""Audit published log fields against generated predicates, after compilation."""

from copy import deepcopy
import json

from examples import asserted, implies
from mongo80 import command_logs as model
from mongo80.terms import Kind, Ref, SameInteger
from unified import eligible


def audit_message(raw, row, db, collection):
    calls = row["calls"]
    if (set(raw) != {"level", "component", "data"} or raw["level"] != calls[model.LEVEL].lower()
            or raw["component"] != calls[model.COMPONENT]):
        raise ValueError("wrong log level or component")
    actual = calls[model.DATA]
    for key, value in raw["data"].items():
        if value == {"$$exists": False}:
            if key not in actual.absent or key in actual.fields:
                raise ValueError("unconstrained absent log field " + key)
            continue
        if key not in actual.fields:
            raise ValueError("missing log field " + key)
        term = actual.fields[key]
        if key == "databaseName":
            if value != db or term != "contract":
                raise ValueError("unexpected log database")
        elif value == {"$$type": "string"} and term in (Kind.STRING, Kind.NONEMPTY):
            continue
        elif value == {"$$type": ["int", "long"]}:
            if not (term in (Kind.POSITIVE, Kind.INTEGER, Kind.INT64)
                    or type(term) is Ref and term.kind is Kind.INT64
                    or type(term) is SameInteger and term.reference.kind in (Kind.POSITIVE, Kind.INT64)):
                raise ValueError("unconstrained log integer " + key)
        elif value == {"$$type": ["double", "int", "long"]} and term is Kind.NONNEGATIVE_NUMBER:
            continue
        elif value == {"$$exists": True} and term is Kind.DOCUMENT:
            continue
        elif type(value) is dict and set(value) == {"$$matchAsDocument"}:
            if term is not Kind.NONEMPTY:
                raise ValueError("log document must originate from a string")
            document = deepcopy(value["$$matchAsDocument"])
            root = set(document) == {"$$matchAsRoot"}
            if root:
                document = document["$$matchAsRoot"]
            if document.get("$db") == db:
                document["$db"] = "contract"
            for verb in ("insert", "find"):
                if verb in document and document[verb] == collection[0]:
                    document[verb] = collection[1]
            asserted(document, row["parsed"][key], "log." + key, root=root)
        else:
            implies(value, term, "log." + key)


def inputs(data, name, i):
    test = data["tests"][i]
    gate = eligible(data, test)
    initial, = data["initialData"]
    client = {"id": "client", "observeLogMessages": {"command": "debug"}}
    db = {"id": "database", "client": "client", "databaseName": initial["databaseName"]}
    coll = {"id": "collection", "database": "database", "collectionName": initial["collectionName"]}
    if name == model.SILENT:
        client["useMultipleMongoses"] = False
        coll["collectionOptions"] = {"writeConcern": {"w": 0}}
    if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
            or set(initial) != {"databaseName", "collectionName", "documents"}
            or set(test) - {"description", "runOnRequirements", "operations", "expectLogMessages"}
            or data["createEntities"] != [{"client": client}, {"database": db}, {"collection": coll}]):
        raise ValueError("unreviewed logging setup")
    operations = []
    for op in test["operations"]:
        if (op["object"] != ("database" if op["name"] == "runCommand" else "collection")
                or set(op) - {"name", "object", "arguments", "expectResult", "expectError"}
                or {"expectResult", "expectError"} <= set(op)):
            raise ValueError("unreviewed logging operation")
        operations.append({"name": op["name"], "arguments": op["arguments"]})
    return {"suite": name, "testIndex": i, "documents": initial["documents"], "operations": operations}


def audit(data, i, plan):
    test = data["tests"][i]
    initial, = data["initialData"]
    measured = [s for s in plan.steps if model.OBSERVE in s.rules]
    checks = ["operationStatus", "commandLogs"]
    for op, call in zip(test["operations"], measured, strict=True):
        fields = call.expect.fields
        if "expectError" in op:
            if (op["expectError"] not in ({"isError": True}, {"isClientError": False})
                    or fields["success"] is not False or fields["error"].fields["domain"] != "server"):
                raise ValueError("expected logged server error")
        elif fields["success"] is not True:
            raise ValueError("unexpected logged error")
        if "expectResult" in op:
            asserted(op["expectResult"], fields["rows"], "log.readback")
            checks.append("rows")
    group, = test["expectLogMessages"]
    expected = {"client": "client"}
    messages = [row for step in measured for row in step.expect.fields["logs"]]
    if model.UNACK in measured[0].rules:
        expected["ignoreExtraMessages"] = True
        messages = measured[0].expect.fields["logs"]
    if {k: v for k, v in group.items() if k != "messages"} != expected:
        raise ValueError("unreviewed log observer")
    for raw, row in zip(group["messages"], messages, strict=True):
        names = initial["collectionName"], plan.steps[0].request["collection"]
        audit_message(raw, row, initial["databaseName"], names)
    return checks


def extract(root):
    for name in model.SUITES:
        suite = model.ROOT + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            if name == model.SERVICE and eligible(data, test)["gate"] == "conditional":
                continue
            vector = inputs(data, name, i)
            plan = model.published(vector)
            checked = audit(data, i, plan)
            yield vector, {"suite": suite, "testIndex": i, "status": "checked",
                           "history": plan.name, "assertions": checked}
