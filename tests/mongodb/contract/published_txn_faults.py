"""Audit first-statement connection faults, including their exact observation window."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import transaction_faults as model
from mongo80.terms import Labels, check
from published_commits import audit_events
from unified import eligible


def audit(plan, data, command):
    suite, index = model.CASES[command]
    write = command == "insert"
    test = data["tests"][index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("ineligible interrupted transaction")
    client = {"id": "client0", "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}
    if not write:
        client["uriOptions"] = {"retryReads": True}
    _, database, collection, _ = data["createEntities"]
    db = database["database"]["databaseName"]
    coll = collection["collection"]["collectionName"]
    source = {"databaseName": db, "collectionName": coll, "documents": []}
    if (data["createEntities"] != [{"client": client},
                                    {"database": {"id": "database0", "client": "client0", "databaseName": db}},
                                    {"collection": {"id": "collection0", "database": "database0", "collectionName": coll}},
                                    {"session": {"id": "session0", "client": "client0"}}]
            or data.get("initialData") != ([source] if write else None)):
        raise ValueError("unknown interrupted transaction actors")
    fault = {"configureFailPoint": "failCommand", "mode": {"times": 1},
             "data": {"failCommands": [command], "closeConnection": True}}
    setup = {"name": "failPoint", "object": "testRunner", "arguments": {"client": "client0", "failPoint": fault}}
    start = {"name": "startTransaction", "object": "session0"}
    end = {"name": "abortTransaction", "object": "session0"}
    begin, call, abort = (s for s in plan.steps if "client.txn_begin" in s.rules or model.CLOSE in s.rules
                          or "client.txn_abort" in s.rules)
    request = call.request
    fields = call.expect.fields
    error = {"errorLabelsContain": [model.TRANSIENT]}
    if not write:
        error["isError"] = True
    args = {"document": request["document"]} if write else {"filter": request["filter"]}
    op = {"object": "collection0", "name": "insertOne" if write else "find", "expectError": error,
          "arguments": {"session": "session0", **args}}
    if (test["operations"] != ([setup, start, op, end] if write else [start, setup, op])
            or request["closeRequest"] != command or fields["closedRequest"] != command
            or not plan.retry_writes or not plan.retry_reads or not request["useSession"]):
        raise ValueError("unrecognized transaction fault")
    require_success(begin)
    require_success(abort)
    labels = fields["reply" if write else "errorReply"].fields["errorLabels"]
    if (fields["success"] is not False or type(labels) is not Labels or model.TRANSIENT not in labels.required
            or fields["error"].fields["streamSocket"] is not True):
        raise ValueError("missing transient label for interrupted statement")
    checks = ["operationStatus", "closeRequest", "transientLabel"]
    if write:
        checks += audit_events("session0", source, test, plan, [begin, call, abort])
        final, = test["outcome"]
        check(final, {**source, "documents": plan.steps[-1].expect.fields["rows"]}, {})
        checks.append("finalDocuments")
    else:
        # The read case stops observing before cleanup. It does not bind the lsid in the event.
        observed, = test["expectEvents"]
        expected, = observed["events"]
        item = deepcopy(expected["commandStartedEvent"])
        event, = fields["events"]
        if (set(observed) != {"client", "events"} or observed["client"] != "client0"
                or set(expected) != {"commandStartedEvent"} or item["command"]["find"] != coll
                or event["database"] != "contract" or "outcome" in test):
            raise ValueError("unrecognized interrupted transaction observer")
        item["command"]["find"] = request["collection"]
        implies(item, {"commandName": event["name"], "databaseName": db, "command": event["command"]}, plan.name)
        checks.append("commandEvents")
    return {"suite": "transactions/unified/" + suite, "testIndex": index, "history": plan.name, "status": "checked",
            "assertions": checks}


def extract(root):
    for command, plan in zip(model.CASES, model.histories(), strict=True):
        suite, _ = model.CASES[command]
        path = root / "src/libmongoc/tests/json/transactions/unified" / (suite + ".json")
        yield audit(plan, json.loads(path.read_text()), command)
