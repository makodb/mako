"""Source-side obligations for the client bulk retry programs."""

import json

from examples import implies, require_success
from mongo80 import retry_client_bulk as model
from mongo80.retry_writes import DATABASE, PREFIX
from mongo80.terms import Bind, Kind, Ref, check
from unified import eligible


PRIMARY = "client0"
DISABLED = "clientRetryWritesFalse"


def inputs(data, suite, i):
    test = data["tests"][i]
    gating = eligible(data, test)
    if gating["gate"] != "candidate" or "replicaset" not in gating["ordinary"]:
        raise ValueError("ordinary replica deployment required")
    client = {"id": PRIMARY, "observeEvents": ["commandStartedEvent"], "useMultipleMongoses": False}
    entities = [{"client": client}]
    if suite == model.SERVER:
        entities.append({"client": {**client, "id": DISABLED, "uriOptions": {"retryWrites": False}}})
    actors = entities + [{"database": {"id": "database0", "client": PRIMARY, "databaseName": DATABASE}},
                         {"collection": {"id": "collection0", "database": "database0", "collectionName": "coll0"}}]
    initial, = data["initialData"]
    if (actors != data["createEntities"] or initial != {"databaseName": DATABASE, "collectionName": "coll0",
                                                         "documents": initial["documents"]}):
        raise ValueError("unexpected client bulk setup")
    setup, operation = test["operations"]
    client_id = operation["object"]
    fault = setup["arguments"]["failPoint"]
    if (client_id not in [e["client"]["id"] for e in entities] or operation["name"] != "clientBulkWrite"
            or set(test) - {"description", "operations", "expectEvents", "outcome"}
            or set(operation) - {"name", "object", "arguments", "expectResult", "expectError"}
            or setup != {"object": "testRunner", "name": "failPoint",
                         "arguments": {"client": client_id, "failPoint": fault}}):
        raise ValueError("unrecognized client bulk fault")
    return {"suite": suite, "testIndex": i, "documents": initial["documents"],
            "retryWrites": client_id == PRIMARY, "arguments": operation["arguments"], "fault": fault}


def audit_events(call, actual, owner):
    events = []
    for i, item in enumerate(call.expect.fields["events"]):
        cmd = item["command"]
        fields = cmd.fields
        ns, = fields["nsInfo"]
        if not ns["ns"].startswith("contract.c_"):
            raise ValueError("unknown client bulk namespace")
        projection = {k: fields[k] for k in ("bulkWrite", "errorsOnly", "ordered", "ops")}
        projection["nsInfo"] = [{"ns": DATABASE + ".coll0"}]
        numbered = "txnNumber" in fields
        if numbered:
            kind = Ref if i else Bind
            if (type(fields["lsid"]["id"]) is not kind or fields["lsid"]["id"].kind is not Kind.UUID4
                    or type(fields["txnNumber"]) is not kind or fields["txnNumber"].kind is not Kind.TXN_NUMBER):
                raise ValueError("client bulk retry identity unconstrained")
            projection["lsid"] = {"$$exists": True}
        elif "txnNumber" not in cmd.absent:
            raise ValueError("transaction number omission unconstrained")
        projection["txnNumber"] = {"$$exists": numbered}
        event = {"commandName": item["name"], "databaseName": item["database"], "command": projection}
        events.append({"commandStartedEvent": event})
    check([{"client": owner, "events": events}], actual, {}, "client bulk events")


def audit(plan, test):
    call, = (s for s in plan.steps if model.RETRY in s.rules)
    op = test["operations"][-1]
    expected = call.expect.fields
    if expected["writeFaultsApplied"] != call.request["writeFaults"] or not call.request["writeFaults"]:
        raise ValueError("unverified client bulk interruption")
    audit_events(call, test["expectEvents"], op["object"])
    assertions = ["faultPlacement", "commandEvents"]
    if "expectError" in op:
        if expected["success"] is not False or "expectResult" in op:
            raise ValueError("missing client bulk exception")
        if model.TOP in call.rules:
            exc = expected["exception"].fields
            labels = exc["errorReply"].fields["errorLabels"].required
            issue = {"errorLabelsContain": list(labels)}
            if exc.get("streamSocket") is True:
                issue["isClientError"] = True
            elif exc["domain"] == "server":
                issue["errorCode"] = exc["code"]
            else:
                raise ValueError("unverified top-level exception")
        else:
            exc = expected["exception"]
            if exc["topLevelError"] or exc["writeErrors"] or set(exc["writeConcernErrors"]) != {"0"}:
                raise ValueError("one write concern exception required")
            issue = {"writeConcernErrors": [{k: exc["writeConcernErrors"]["0"][k] for k in ("code", "message")}]}
        check(issue, op["expectError"], {}, "bulk exception")
        assertions.append("writeError")
    else:
        require_success(call)
        implies(op["expectResult"], expected["result"], "client bulk result")
        assertions.append("writeResult")
    if "outcome" in test:
        require_success(plan.steps[-1])
        check([{"databaseName": DATABASE, "collectionName": "coll0",
                "documents": plan.steps[-1].expect.fields["rows"]}], test["outcome"], {}, "client bulk outcome")
        assertions.append("finalDocuments")
    return assertions


def extract(root):
    for suite in model.SUITES:
        name = PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            if eligible(data, test)["gate"] != "candidate":
                continue
            row = inputs(data, suite, i)
            plan = model.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit(plan, test)}
