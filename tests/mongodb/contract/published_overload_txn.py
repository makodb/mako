"""Translate declared transaction inputs before auditing published checks."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import overload_txn as model
from mongo80.terms import Long, Ref, check
from published_commits import audit_op
from unified import eligible


CLIENT, SESSION = "client0", "session0"
DB, COLL = "transaction-tests", "test"


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
            or set(test) - {"description", "operations", "outcome", "expectEvents", "runOnRequirements"}
            or test.get("runOnRequirements") != ([{"serverless": "forbid"}] if suite == "commit" else None)
            or data["initialData"] != [{"databaseName": DB, "collectionName": COLL, "documents": []}]
            or data["createEntities"] != [
                {"client": {"id": CLIENT, "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": CLIENT, "databaseName": DB}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": COLL}},
                {"session": {"id": SESSION, "client": CLIENT}}]):
        raise ValueError("unreviewed transaction actors or profile")
    steps = []
    fault = position = None
    for op in test["operations"]:
        name, args = op["name"], dict(op.get("arguments", {}))
        if set(op) - {"name", "object", "arguments", "expectError", "expectResult"}:
            raise ValueError("unknown transaction operation fields")
        if name == "failPoint":
            if (fault or op != {"name": name, "object": "testRunner",
                                "arguments": {"client": CLIENT, "failPoint": args["failPoint"]}}):
                raise ValueError("unexpected transaction interruption")
            fault = args["failPoint"]
            continue
        if name in ("insertOne", "find"):
            if op["object"] != "collection0" or args.pop("session") != SESSION:
                raise ValueError("incorrect transaction session")
        elif op["object"] != SESSION:
            raise ValueError("incorrect transaction control")
        if fault and position is None and {"insertOne": "insert"}.get(name, name) == model.SUITES[suite]:
            position = len(steps)
        steps.append({"name": name, "arguments": args})
    if position is None:
        raise ValueError("no command to interrupt")
    return {"suite": suite, "testIndex": index, "steps": steps, "position": position, "fault": fault}


def events(plan, calls, test):
    group, = test["expectEvents"]
    if group["client"] != CLIENT or set(group) != {"client", "events"}:
        raise ValueError("unknown transaction monitor")
    owner, = (s.expect.fields["lsid"]["id"] for s in plan.steps if "client.session_id" in s.rules)
    attempts = [e for s in calls for e in s.expect.fields["events"]]
    for item, event in zip(group["events"], attempts, strict=True):
        start = item["commandStartedEvent"]
        name, command = event["name"], event["command"]
        if (set(item) != {"commandStartedEvent"} or start["commandName"] != name
                or set(start) not in ({"commandName"}, {"command", "commandName", "databaseName"})):
            raise ValueError("unexpected transaction command")
        if "command" not in start:
            continue
        db = DB if event["database"] == "contract" else event["database"]
        if start["databaseName"] != db:
            raise ValueError("unexpected transaction database")
        published = deepcopy(start["command"])
        if "lsid" in published:
            if (published.pop("lsid") != {"$$sessionLsid": SESSION}
                    or command.fields["lsid"] != {"id": Ref(owner.name)}):
                raise ValueError("transaction session reference")
        if "txnNumber" in published:
            number = command.fields["txnNumber"]
            if type(number) is not Long or published.pop("txnNumber") != {"$numberLong": str(number)}:
                raise ValueError("transaction number or width")
        if name in ("insert", "find") and name in published:
            if published[name] != COLL:
                raise ValueError("unexpected collection")
            published[name] = plan.steps[-1].request["collection"]
        implies(published, command, "transaction." + name)


def audit(row, plan, offsets, test):
    calls = [plan.steps[i] for i in offsets]
    interrupted = calls[row["position"]]
    if interrupted.request["overloadFaults"] != interrupted.expect.fields["overloadApplied"]:
        raise ValueError("missing transaction fault obligation")
    checked = ["faultPlacement"]
    operations = [op for op in test["operations"] if op["name"] != "failPoint"]
    for raw, step in zip(operations, calls, strict=True):
        if "expectError" in raw:
            if (raw["expectError"] != {"isError": True} or "expectResult" in raw
                    or step.expect.fields["success"] is not False):
                raise ValueError("expected transaction failure")
            checked.append("operationError")
        else:
            checked.append(audit_op(raw, step))
    events(plan, calls, test)
    checked.append("commandEvents")
    if "outcome" in test:
        require_success(plan.steps[-1])
        state = [{"databaseName": DB, "collectionName": COLL, "documents": plan.steps[-1].expect.fields["rows"]}]
        check(state, test["outcome"], {}, "committed documents")
        checked.append("finalDocuments")
    return list(dict.fromkeys(checked))


def extract(root):
    for suite in model.SUITES:
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            row = inputs(data, suite, index)
            plan, offsets = model.compile_program(row)
            yield row, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                        "assertions": audit(row, plan, offsets, test)}
