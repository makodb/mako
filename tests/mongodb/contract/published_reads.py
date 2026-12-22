"""Extract small read inputs and independently audit the corresponding assertions."""

import json

from examples import implies, require_success
from mongo80 import estimated
from mongo80.terms import Contains, Kind
from unified import eligible


def observed_count(data, test, item):
    [initial] = data["initialData"]
    base = initial["collectionName"]
    entities = {e["collection"]["id"]: e["collection"] for e in data["createEntities"] if "collection" in e}
    *before, operation = test["operations"]
    if operation["name"] != "estimatedDocumentCount":
        raise ValueError("expected estimated count")
    target = entities[operation["object"]]["collectionName"]
    [events] = test["expectEvents"]
    event = events["events"][-1]["commandStartedEvent"]
    if event["commandName"] != "count" or event["databaseName"] != initial["databaseName"]:
        raise ValueError("unrecognized count event")
    cmd = event["command"]
    if before and before[0]["name"] == "failPoint":
        [fail] = before
        [client] = [e["client"] for e in data["createEntities"] if "client" in e]
        if client["uriOptions"]["retryReads"] is not False or len(events["events"]) != 1:
            raise ValueError("count error examples require a single attempt")
        spec = fail["arguments"]["failPoint"]
        if (spec["mode"] != {"times": 1} or spec["configureFailPoint"] != "failCommand"
                or spec["data"]["failCommands"] != ["count"]):
            raise ValueError("unsupported published count failure")
        peer = estimated.Case(spec["data"].get("closeConnection", False))
        plan, (reply,) = peer.compile()
        if peer not in estimated.CASES or cmd != {"count": base} or target != base:
            raise ValueError("unregistered count peer case")
        expected = plan.steps[0].expect.fields
        if peer.close:
            if reply is not None or operation["expectError"] != {"isError": True} or expected["success"]:
                raise ValueError("missing local failure after dropped reply")
        elif (reply["code"] != spec["data"]["errorCode"] or
              operation["expectError"]["errorCode"] != expected["error"].fields["code"]):
            raise ValueError("unexpected server error code")
        return None, plan.name, ["oneCountCommand", "driverFailure"]
    item = {**item, "source": "collection" if target == base else "absent", "documents": initial["documents"],
            "options": operation.get("arguments", {})}
    if before:
        drop, create = before
        args = create["arguments"]
        db, = (e["database"] for e in data["createEntities"] if "database" in e)
        if (drop != {"name": "dropCollection", "object": db["id"], "arguments": {"collection": target}}
                or db["databaseName"] != initial["databaseName"] or db["client"] != events["client"]
                or entities[operation["object"]]["database"] != db["id"] or create["object"] != db["id"]
                or create["name"] != "createCollection" or args["collection"] != target or args["viewOn"] != base):
            raise ValueError("unrecognized view setup")
        item.update(source="view", pipeline=args["pipeline"])
    plan = estimated.count_case(item)
    last = plan.steps[-1]
    actual = last.expect.fields
    [started] = actual["events"]
    fields = started["command"].fields
    if fields["count"] != last.request["collection"]:
        raise ValueError("inconsistent count namespace")
    implies(cmd, {**fields, "count": target}, plan.name + ".command")
    implies(operation["expectResult"], actual["count"], plan.name + ".value")
    labels = ["countStartedFields", "countResult"]
    if before:
        dropped, created, _ = events["events"]
        cleanup = plan.steps[-3]
        event, = cleanup.expect.fields["events"]
        accepted, absent = cleanup.expect.fields["native"].choices
        if (cleanup.request != {"api": "mongoc_collection_drop_with_opts", "collection": fields["count"],
                                "observeCleanup": True} or estimated.CLEAN not in cleanup.rules
                or accepted != Contains({"success": True}, ("error",)) or absent.fields["success"] is not False
                or absent.fields["error"].fields != {"code": 26, "domain": "server", "message": Kind.NONEMPTY}
                or event["database"] != "contract" or event["name"] != "drop"
                or event["command"].fields != {"drop": fields["count"]}):
            raise ValueError("inconsistent count view cleanup")
        implies(dropped, {"commandStartedEvent": {"commandName": event["name"], "command": {"drop": target},
                                                   "databaseName": initial["databaseName"]}}, plan.name + ".drop")
        setup = plan.steps[-2]
        require_success(setup)
        event, = setup.expect.fields["events"]
        command = event["command"].fields
        if (command["create"] != fields["count"] or command["viewOn"] != plan.steps[0].request["collection"]
                or event["database"] != "contract" or event["name"] != "create"):
            raise ValueError("inconsistent count view creation")
        remapped = {**command, "create": target, "viewOn": base}
        implies(created, {"commandStartedEvent": {"commandName": event["name"], "command": remapped,
                                                   "databaseName": initial["databaseName"]}}, plan.name + ".view")
        labels += ["viewCreated", "viewDropped"]
    elif len(events["events"]) != 1:
        raise ValueError("unexpected count setup")
    return item, plan.name, labels


def session_source(data, test, item):
    [operation] = test["operations"]
    [db] = [e["database"] for e in data["createEntities"] if "database" in e]
    if (operation["name"] != "aggregate" or operation["object"] != db["id"] or db["databaseName"] != "admin"):
        raise ValueError("unrecognized local sessions example")
    opts = dict(operation["arguments"])
    item = {**item, "pipeline": opts.pop("pipeline"), "options": opts}
    plan = estimated.session_case(item)
    implies(operation["expectResult"], plan.steps[-1].expect.fields["rows"], plan.name + ".rows")
    return item, plan.name, ["projectedRows"]


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in ("estimatedDocumentCount", "estimatedDocumentCount-comment", "db-aggregate"):
        data = json.loads((folder / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            location = {"suite": suite, "testIndex": i}
            classification = eligible(data, test)
            if classification["gate"] == "other-version":
                yield None, {**location, "status": "other-version"}
                continue
            profile = "replicaset" if suite == "db-aggregate" else "single"
            if classification["gate"] != "candidate" or profile not in classification["ordinary"]:
                raise ValueError("unreviewed read requirements")
            audit = session_source if suite == "db-aggregate" else observed_count
            vector, name, assertions = audit(data, test, location)
            yield vector, {**location, "status": "checked", "assertions": assertions, "history": name}
