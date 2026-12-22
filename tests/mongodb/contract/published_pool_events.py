"""Source-only audit for the six pool programs skipped by the C runner."""

import json

from mongo80 import monitor_recovery, pool_events as model
from published_recovery import CLEAR, UNKNOWN, count_event
from unified import eligible


READY = {"poolReadyEvent": {}}
CLOSED = {"connectionClosedEvent": {}}
CHANGED = {"serverDescriptionChangedEvent": {}}


def runner(name, **args):
    return {"name": name, "object": "testRunner", "arguments": args}


def fault(request, *, disable=False):
    point = {"configureFailPoint": "failCommand"}
    if disable:
        point["mode"] = "off"
    else:
        key = "skip" if "skip" in request else "times"
        point.update(mode={key: request[key]}, data={"failCommands": ["hello", "isMaster"],
                      "appName": request["options"]["appname"], **request["fault"]})
    return runner("failPoint", client="setupClient", failPoint=point)


def header(plan, data, test):
    step, = plan.steps
    req = step.request
    keys = {"description", "schemaVersion", "runOnRequirements", "createEntities", "tests"}
    setup = [{"client": {"id": "setupClient", "useMultipleMongoses": False}}]
    if "collection" in req:
        keys.add("initialData")
        initial = [{"collectionName": req["collection"], "databaseName": model.DATABASE, "documents": []}]
        if data["initialData"] != initial:
            raise ValueError("unreviewed initial pool fixture")
    topo = "single" if plan.profile == "standalone" else "replicaset"
    gate = eligible(data, test)
    if (set(data) != keys or data["createEntities"] != setup or gate["gate"] != "candidate"
            or topo not in gate["ordinary"]):
        raise ValueError("unexpected pool profile")
    return req


def entities(request, events):
    client = {"id": "client", "observeEvents": events, "uriOptions": request["options"]}
    entries = [{"client": client}]
    if "collection" in request:
        client.update(useMultipleMongoses=False)
        entries.extend([{"database": {"id": "database", "client": "client", "databaseName": model.DATABASE}},
                        {"collection": {"id": "collection", "database": "database",
                                        "collectionName": request["collection"]}}])
    if "filter" in request:
        entries.append({"thread": {"id": "thread1"}})
    return runner("createEntities", entities=entries)


def population(plan, req):
    suite = plan.suite
    observed, waits = {
        model.ERROR: ([CHANGED, CLEAR, READY], [READY, CLEAR, UNKNOWN]),
        model.KEEP: ([READY, CLEAR, CLOSED], [READY, CLOSED]),
        model.DESCRIPTION: ([CHANGED, CLOSED], [CHANGED, CLOSED]),
    }[suite]
    steps = [fault(req), entities(req, [next(iter(e)) for e in observed]),
             *(count_event(e, 1, wait=True) for e in waits)]
    expected = {"operations": steps}
    checks = ["faultPlacement", "createEntities", "waitForEvent"]
    if suite == model.ERROR:
        def ping(body):
            return {"name": "runCommand", "object": "database", "arguments": {"command": body, "commandName": "ping"}}
        first, second = map(ping, req["pings"])
        first.update(expectError={"isError": True})
        steps.extend([first, fault(req, disable=True), second, count_event(READY, 2)])
        checks.extend(["runCommand", "assertEventCount"])
    elif suite == model.KEEP:
        steps.append(count_event(CLEAR, 0))
        checks.append("assertEventCount")
    else:
        expected["expectEvents"] = [{"client": "client", "eventType": "sdam", "events": [CHANGED]}]
        checks.append("sdam")
    return expected, checks


def interrupted(plan, req):
    step, = plan.steps
    result = step.expect
    write = step.command == "update"
    command = "updateOne" if write else "find"
    operation = {"name": command, "object": "collection", "arguments": {"filter": req["filter"]}}
    if write:
        operation["arguments"]["update"] = req["update"]
    if not result["success"]:
        operation["expectError"] = {"isError": True}
    phases = ["commandFailedEvent", "commandSucceededEvent"]
    if not plan.index:
        phases.reverse()
    events = ["poolClearedEvent", "connectionClosedEvent", "commandStartedEvent", *phases,
              "connectionCheckedOutEvent", "connectionCheckedInEvent"]
    steps = [entities(req, events),
             {"name": "insertOne", "object": "collection", "arguments": {"document": req["insert"]}},
             runner("runOnThread", thread="thread1", operation=operation),
             fault(req), runner("waitForThread", thread="thread1")]
    callbacks = []
    for event in result["cmap"]:
        name, = event
        callbacks.append(event if name == "poolClearedEvent" else {name: {}})
    groups = [{"client": "client", "eventType": "command", "events": result["commands"]},
              {"client": "client", "eventType": "cmap", "events": callbacks}]
    outcome = [{"collectionName": req["collection"], "databaseName": model.DATABASE, "documents": result["outcome"]}]
    checks = ["faultPlacement", "createEntities", "insertOne", "runOnThread", command, "waitForThread",
              "command", "cmap", "readback"]
    return {"operations": steps, "expectEvents": groups, "outcome": outcome}, checks


def audit(plan, data):
    test = data["tests"][plan.index]
    req = header(plan, data, test)
    build = interrupted if plan.suite == model.INTERRUPT else population
    expected, checks = build(plan, req)
    actual = {k: v for k, v in test.items() if k != "description"}
    if json.dumps(expected, sort_keys=True) != json.dumps(actual, sort_keys=True):
        raise ValueError("unreviewed published pool sequence " + plan.name)
    return checks


def extract(root):
    for plan in model.histories():
        suite = monitor_recovery.ROOT + plan.suite
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        yield {"suite": suite, "testIndex": plan.index, "status": "checked",
               "history": plan.name, "assertions": audit(plan, data)}


def installed():
    from mongo80 import pool_faults
    return {(monitor_recovery.ROOT + p.suite + ".json", p.index): p for p in pool_faults.histories()}


def installation(row, plan, data=None):
    """Pin both positions when the runner explicitly turns off the fault."""
    from mongo80 import pool_faults
    if (row["gate"] != "candidate" or row.get("history") != plan.name.removeprefix("native-")
            or "faultPlacement" not in row.get("checked", [])
            or row["suite"] != monitor_recovery.ROOT + plan.suite + ".json" or row["testIndex"] != plan.index):
        raise ValueError("unregistered public observer fault")
    slots = pool_faults.positions(plan)
    if row["operations"].count("failPoint") != len(slots):
        raise ValueError("incomplete pool control schedule")
    if data is not None:
        ops = data["tests"][plan.index]["operations"]
        for i, key in zip(slots, ("install", "off")):
            expected = runner("failPoint", client="setupClient", failPoint=plan.steps[0].request[key])
            if json.dumps(expected, sort_keys=True) != json.dumps(ops[i], sort_keys=True):
                raise ValueError("unreviewed pool server control")
    return {"history": plan.name, "paths": [f"/tests/{plan.index}/operations/{i}" for i in slots]}
