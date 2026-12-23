"""Cross-check the C getter contracts against all four load balanced log and SDAM examples."""

import json

from mongo80 import balanced_logs as model
from mongo80.terms import HexObjectId
import published_balance as pool
import published_logs
import published_selection
import published_topology


FILES = {name + ".json": i for i, name in enumerate(model.SOURCES)}
LABELS = ("topologyEvents", "topologyLogs", "serviceLogs", "selectionLogs")
CHECKS = ("loadBalanced", "operationStatus", "connectionLifetime")


def selected(row):
    return row.get("suite") in FILES and row.get("testIndex") == 0


def controls(i):
    guard = {"topologies": ["load-balanced"]}
    if i < 2:
        guard["minServerVersion"] = "4.4"
        return {"schemaVersion": ("1.20", "1.16")[i], "runOnRequirements": [guard]}
    if i == 2:
        db, collection = "logging-server-connection-id-tests", "logging-tests-collection"
        client = {"id": "client", "observeLogMessages": {"command": "debug"}}
    else:
        db, collection = "logging-tests", "server-selection"
        client = {"id": "client", "uriOptions": {"heartbeatFrequencyMS": 500},
                  "observeLogMessages": {"serverSelection": "debug"}, "observeEvents": ["serverDescriptionChangedEvent"]}
    entities = [{"client": client}, {"database": {"id": "database", "client": "client", "databaseName": db}},
                {"collection": {"id": "collection", "database": "database", "collectionName": collection}}]
    layout = {"schemaVersion": "1.13", "createEntities": entities}
    if i == 2:
        layout["initialData"] = [{"databaseName": db, "collectionName": collection, "documents": []}]
    else:
        layout["runOnRequirements"] = [guard]
    return layout


def operations(i):
    def action(name, **args):
        return {"name": name, "object": "testRunner", "arguments": args}
    insert = {"object": "collection", **model.INSERT}
    if i == 2:
        return [insert, {"object": "collection", **model.FAIL, "expectError": {"isError": True}}]
    if i == 3:
        event = {"serverDescriptionChangedEvent": {"newDescription": {"type": model.ROLE}}}
        return [action("waitForEvent", client="client", event=event, count=1), insert]
    change = "topologyDescriptionChangedEvent"
    client = {"id": "client", "observeEvents": [change]}
    if i:
        client["observeLogMessages"] = {"topology": "debug"}
    else:
        client["observeEvents"].extend(["topologyOpeningEvent", "topologyClosedEvent"])
    return [action("createEntities", entities=[{"client": client}]),
            action("waitForEvent", client="client", event={change: {}}, count=2),
            {"name": "close", "object": "client"}]


def events():
    change = "topologyDescriptionChangedEvent"
    return [{"client": "client", "eventType": "sdam", "events": [
        {"topologyOpeningEvent": {}},
        {change: {"previousDescription": {"type": "Unknown"}, "newDescription": {}}},
        {change: {"newDescription": {"type": model.MODE}}},
        {change: {"newDescription": {"type": "Unknown"}}},
        {"topologyClosedEvent": {}}]}]


def log_steps(plan):
    return [step for step in plan.steps if step.expect.fields.get("logs")]


def audit(i, data):
    plan = model.histories()[i]
    pool.exact({k: v for k, v in data.items() if k not in ("description", "tests")}, controls(i))
    pool.exact(len(data["tests"]), 2 if i == 2 else 1)
    test = data["tests"][0]
    expected = {"operations": operations(i)}
    if i == 0:
        expected["expectEvents"] = events()
    else:
        if i == 2:
            expected["runOnRequirements"] = pool.GUARD
        group, = test["expectLogMessages"]
        expected["expectLogMessages"] = [{"client": "client", "messages": group["messages"]}]
    pool.exact({k: v for k, v in test.items() if k != "description"}, expected)
    if i < 2:
        wait, push, destroy = plan.steps[-3:]
        if (wait.request.get("waitFor") != "topology" or wait.request.get("count") != 2
                or push.request["api"] != model.select.POOL + "push"
                or destroy.request["api"] != model.select.POOL + "destroy"
                or "ignoreMessages" in destroy.request):
            raise ValueError("invalid load balanced topology lifetime")
        changes = destroy.expect.fields["discovery"][1:-1]
        pool.exact([(c[model.events.CHANGE + "previous_description"], c[model.events.CHANGE + "new_description"])
                    for c in changes], [("Unknown", model.MODE), (model.MODE, model.MODE), (model.MODE, "Unknown")])
        if i == 1:
            for msg, log in zip(group["messages"], destroy.expect.fields["logs"], strict=True):
                if published_topology.audit_log(msg, log):
                    raise ValueError("optional load balanced log field")
    elif i == 2:
        insert, reject = log_steps(plan)
        if (insert.expect.fields["success"] is not True or reject.expect.fields["success"] is not False or
                reject.expect.fields["error"].fields["domain"] != "server"):
            raise ValueError("missing insert or find log outcome")
        rows = insert.expect.fields["logs"] + reject.expect.fields["logs"]
        for msg, row in zip(group["messages"], rows, strict=True):
            if (msg["data"].get("serviceId") != {"$$type": "string"} or
                    row["calls"][model.log.DATA].fields["serviceId"] != HexObjectId(model.SERVICE)):
                raise ValueError("missing hexadecimal service identifier")
            source, = data["initialData"]
            names = (source["collectionName"], insert.request["collection"])
            published_logs.audit_message(msg, row, source["databaseName"], names)
    else:
        wait, insert = plan.steps[4:6]
        if (wait.request.get("waitFor") != "server" or wait.request.get("count") != 1
                or wait.expect.fields.get("descriptions") != [{"type": model.ROLE}]
                or insert.expect.fields["success"] is not True):
            raise ValueError("missing load balancer selection")
        published_selection.messages(test, insert.expect.fields)
    return plan


def extract(root):
    for file, i in FILES.items():
        plan = audit(i, json.loads((root / "src/libmongoc/tests/json" / file).read_bytes()))
        yield {"suite": model.SOURCES[i], "testIndex": 0, "history": plan.name,
               "status": "checked", "assertions": [*CHECKS, LABELS[i]]}


def linked(row):
    i = FILES[row["suite"]]
    plan = model.histories()[i]
    if (not selected(row) or row.get("gate") != "conditional" or row.get("history") != plan.name or
            row.get("checked") != [*CHECKS, LABELS[i]] or row.get("topologies") != ["load-balanced"]
            or row.get("ordinary") != []):
        raise ValueError("wrong conditional log case")
    pool.exact(row.get("fileRequirements"), controls(i).get("runOnRequirements"))
    pool.exact(row.get("testRequirements"), pool.GUARD if i == 2 else None)
    pool.exact(row.get("operations"), [op["name"] for op in operations(i)])
    return plan


def disposition(row, site):
    plan = linked(row)
    i = FILES[row["suite"]]
    groups = events() if not i else []
    logs = []
    if i:
        component = ("", "topology", "command", "serverSelection")[i]
        messages = [{"component": component} for s in log_steps(plan) for _ in s.expect.fields["logs"]]
        logs = [{"client": "client", "messages": messages}]
    pool.verify_site(pool.assertions(0, operations(i), groups, logs), site)
    return "modeled", LABELS[i] + "/" + site["kind"]
