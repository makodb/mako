"""Published second-statement interruptions on multiple mongoses."""

import json

from examples import require_success
from mongo80 import pin_statements as model, pinning
from mongo80.terms import IfPresent, Labels, check
from published_commits import audit_events, audit_op
from published_pinning import CLIENT, COLL, OBSERVATIONS, SESSION, audit_owner, fault_placement, target
from unified import eligible


DB = "transaction-tests"
INPUTS = {
    "insertOne": {"document"}, "insertMany": {"documents"},
    "updateOne": {"filter", "update"}, "updateMany": {"filter", "update"},
    "deleteOne": {"filter"}, "deleteMany": {"filter"}, "replaceOne": {"filter", "replacement"},
    "findOneAndDelete": {"filter"}, "findOneAndReplace": {"filter", "replacement", "returnDocument"},
    "findOneAndUpdate": {"filter", "update", "returnDocument"},
    "find": {"filter"}, "countDocuments": {"filter"}, "aggregate": {"pipeline"},
    "distinct": {"fieldName", "filter"}, "runCommand": {"command", "commandName"},
    "bulkWrite": {"requests"}, "clientBulkWrite": {"models"},
}


def inputs(data, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or gate["ordinary"] != ["sharded"]
            or set(test) - {"description", "operations", "expectEvents", "outcome", "runOnRequirements"}
            or test.get("runOnRequirements") != ([{"minServerVersion": "8.0"}]
                                                if test["operations"][3]["name"] == "clientBulkWrite" else None)
            or data["createEntities"] != [
                {"client": {"id": CLIENT, "useMultipleMongoses": True, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": CLIENT, "databaseName": DB}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": COLL}},
                {"session": {"id": SESSION, "client": CLIENT}}]):
        raise ValueError("unreviewed sharded transaction actors")
    source, = data["initialData"]
    if source != {"databaseName": DB, "collectionName": COLL, "documents": source["documents"]}:
        raise ValueError("unexpected transaction seed")
    steps = []
    operations = list(test["operations"])
    fault = target(operations.pop(2))
    for op in operations:
        if set(op) - {"name", "object", "arguments", "expectResult", "expectError"}:
            raise ValueError("unreviewed statement fields")
        name, args = op["name"], dict(op.get("arguments", {}))
        if name in OBSERVATIONS:
            if op["object"] != "testRunner" or args != {"session": SESSION}:
                raise ValueError("wrong session accessor")
            name, args = pinning.SAMPLE, {}
        elif name in INPUTS:
            actor = {"runCommand": "database0", "clientBulkWrite": CLIENT}.get(name, "collection0")
            if (op["object"] != actor or args.pop("session", None) != SESSION
                    or set(args) != INPUTS[name]):
                raise ValueError("unreviewed statement actor or options")
        elif op["object"] != SESSION:
            raise ValueError("wrong transaction owner")
        steps.append({"name": name, "arguments": args})
    return {"suite": model.SUITE, "testIndex": index, "documents": source["documents"], "steps": steps,
            "fault": fault}


def failure(step, expected):
    fields = step.expect.fields
    failed = fields["server"] == 0 if "server" in fields else fields["success"] is False
    if (not failed or not expected
            or set(expected) - {"errorLabelsContain", "errorLabelsOmit", "errorCodeName"}):
        raise ValueError("expected a statement error with label constraints")
    reply = "errorReply" if step.command in ("find", "aggregate") and "count" not in fields else "reply"
    if step.command == "bulkWrite":
        exception = fields["exception"].fields
        if exception["topLevelError"] is not True or "result" not in step.expect.absent:
            raise ValueError("client bulk requires a top-level error without a partial result")
        labels = exception["errorReply"].fields["errorLabels"]
    else:
        labels = fields[reply].fields["errorLabels"]
    optional = isinstance(labels, IfPresent)
    labels = labels.pattern if optional else labels
    wanted = set(expected.get("errorLabelsContain", []))
    if (type(labels) is not Labels or wanted and optional or not wanted <= set(labels.required)
            or not set(expected.get("errorLabelsOmit", [])) <= set(labels.forbidden)):
        raise ValueError("statement error labels missing")
    if "errorCodeName" in expected:
        failed = fields["routerEvents"][1].fields["failure"]
        if failed.fields["codeName"] != expected["errorCodeName"]:
            raise ValueError("wrong monitored command error name")
        # CDRIVER-3147. A merged insert result lacks the command's codeName.
        return ["statementLabels", "monitoredCodeName"]
    return ["statementLabels"]


def audit(plan, offsets, source, test):
    ops = list(test["operations"])
    calls = [plan.steps[i] for i in offsets]
    checked = [fault_placement(calls[2], ops.pop(2))]
    for op, step in zip(ops, calls, strict=True):
        if op["name"] in OBSERVATIONS:
            if set(op) != {"name", "object", "arguments"}:
                raise ValueError("unsupported session check")
            require_success(step)
            checked.append(audit_owner(op, step))
        elif "expectError" in op:
            if step is not calls[2] or "expectResult" in op:
                raise ValueError("unexpected transaction error site")
            checked.extend(failure(step, op["expectError"]))
        else:
            checked.append(audit_op(op, step))
    checked.extend(audit_events(SESSION, source, test, plan, calls))
    final = plan.steps[-1]
    require_success(final)
    check([{"databaseName": DB, "collectionName": COLL, "documents": final.expect.fields["rows"]}],
          test["outcome"], {}, "visible state")
    return list(dict.fromkeys([*checked, "finalDocuments"]))


def extract(root):
    name = pinning.PREFIX + model.SUITE
    data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
    for i, test in enumerate(data["tests"]):
        row = inputs(data, i)
        plan, offsets = model.compile_program(row)
        checked = audit(plan, offsets, data["initialData"][0], test)
        yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name, "assertions": checked}
    # The runner examples specify an object token and a numeric transaction
    # number. Audit their own assertions against the very same input programs.
    runner = "unified/poc-transactions-mongos-pin-auto"
    examples = json.loads((root / "src/libmongoc/tests/json" / (runner + ".json")).read_text())
    for i, test in enumerate(examples["tests"]):
        row = inputs(examples, i)
        if row != inputs(data, i):
            raise ValueError("runner pinning inputs require a separate program")
        plan, offsets = model.compile_program(row)
        checked = audit(plan, offsets, examples["initialData"][0], test)
        yield None, {"suite": runner, "testIndex": i, "status": "checked", "history": plan.name,
                     "assertions": checked}
