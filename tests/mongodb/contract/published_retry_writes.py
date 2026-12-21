"""Compile inputs first, then audit the upstream retryable-write assertions."""

import json

from examples import implies, require_success
from mongo80 import retry_writes as model
from mongo80.terms import Bind, Kind, Ref, check
from unified import eligible


def setup(data, suite, test):
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("unexpected retryable write condition")
    client = {"id": "client0", "observeEvents": ["commandStartedEvent"]}
    if suite not in (model.OUTPUT, model.SILENT):
        client["useMultipleMongoses"] = suite in model.MULTI
    db = {"id": "database0", "client": "client0", "databaseName": model.DATABASE}
    name = "coll0" if suite in (model.SILENT, model.OUTPUT) else "coll"
    collection = {"id": "collection0", "database": "database0", "collectionName": name}
    if suite == model.SILENT:
        collection["collectionOptions"] = {"writeConcern": {"w": 0}}
    if data["createEntities"] != [{"client": client}, {"database": db}, {"collection": collection}]:
        raise ValueError("unexpected retryable write actors")
    if suite == model.SILENT:
        if "initialData" in data:
            raise ValueError("unacknowledged write requires an unused namespace")
        return []
    initial, = data["initialData"]
    if (set(initial) != {"databaseName", "collectionName", "documents"}
            or initial["databaseName"] != model.DATABASE
            or initial["collectionName"] != ("mergeCollection" if suite == model.OUTPUT else name)
            or suite == model.OUTPUT and initial["documents"]):
        raise ValueError("unexpected retryable write setup")
    return initial["documents"]


def inputs(data, suite, index):
    test = data["tests"][index]
    documents = setup(data, suite, test)
    *before, op = test["operations"]
    if (op["object"] != "collection0" or set(op) - {"object", "name", "arguments", "expectResult", "expectError"}
            or set(test) - {"description", "operations", "outcome", "expectEvents", "runOnRequirements"}):
        raise ValueError("unexpected write operation")
    row = {"suite": suite, "testIndex": index, "operation": op["name"], "arguments": op["arguments"],
           "documents": documents}
    if before:
        setup_op, = before
        fault = setup_op["arguments"]["failPoint"]
        if setup_op != {"object": "testRunner", "name": "failPoint",
                        "arguments": {"client": "client0", "failPoint": fault}}:
            raise ValueError("unexpected retryable write interruption")
        row["fault"] = fault
    return row


def audit_events(call, published):
    events = []
    for event in call.expect.fields["events"]:
        command = event["command"]
        numbered = "txnNumber" in command.fields
        if numbered:
            kind = Bind if not events else Ref
            number = command.fields["txnNumber"]
            if type(number) is not kind or number.kind != Kind.TXN_NUMBER:
                raise ValueError("expected a positive transaction number")
        elif "txnNumber" not in command.absent:
            raise ValueError("txnNumber presence is unconstrained")
        events.append({"commandStartedEvent": {"commandName": event["name"],
                                               "command": {"txnNumber": {"$$exists": numbered}}}})
    check([{"client": "client0", "events": events}], published, {}, "write events")


def audit(plan, test):
    call, = (s for s in plan.steps if model.RULES.intersection(s.rules))
    assertions = []
    if "writeFaults" in call.request:
        fault = test["operations"][0]["arguments"]["failPoint"]
        actions = model.schedule(fault)
        if call.expect.fields["writeFaultsApplied"] != actions or call.request["writeFaults"] != actions:
            raise ValueError("retry schedule mismatch")
        assertions.append("connectionLoss")
    op = test["operations"][-1]
    if "expectError" in op:
        if (op["expectError"] != {"isError": True} or call.expect.fields["success"] is not False
                or call.expect.fields["error"].fields.get("streamSocket") is not True or "expectResult" in op):
            raise ValueError("expected an exhausted retry")
        assertions.append("writeError")
    else:
        require_success(call)
        if "expectResult" in op:
            result = op["expectResult"]
            if set(result) == {"$$unsetOrMatches"}:
                result = result["$$unsetOrMatches"]
            reply = call.expect.fields["reply"]
            if call.command == "findAndModify":
                reply = reply.fields["value"]
            implies(result, reply, "write result")
            assertions.append("writeResult")
        else:
            assertions.append("writeSuccess")
    if "expectEvents" in test:
        audit_events(call, test["expectEvents"])
        assertions.append("commandEvents")
    if "outcome" in test:
        require_success(plan.steps[-1])
        outcome = [{"databaseName": model.DATABASE, "collectionName": "coll",
                    "documents": plan.steps[-1].expect.fields["rows"]}]
        check(outcome, test["outcome"], {}, "retry outcome")
        assertions.append("finalDocuments")
    return assertions


def extract(root):
    for suite in model.SUITES:
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            row = inputs(data, suite, index)
            plan = model.compile_program(row)
            yield row, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                        "assertions": audit(plan, test)}
