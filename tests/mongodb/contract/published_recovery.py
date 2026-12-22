"""Audit SDAM fault boundaries, operation input and independent recovery readback."""

import json

from examples import asserted
from mongo80 import monitor_recovery as model
from mongo80.terms import ElapsedMillis
from unified import eligible


def setup(data, suite, index, plan):
    test = data["tests"][index]
    gate = eligible(data, test)
    group = {"client": {"id": "setupClient", "useMultipleMongoses": False}}
    initial = {"collectionName": suite, "databaseName": model.DATABASE, "documents": []}
    if (set(data) != {"description", "runOnRequirements", "schemaVersion", "createEntities", "initialData", "tests"}
            or data["createEntities"] != [group] or data["initialData"] != [initial]
            or gate["gate"] != "candidate" or "single" not in gate["ordinary"]
            or set(test) != {"description", "operations", "expectEvents", "outcome"}):
        raise ValueError("unreviewed standalone monitor example")
    client = {"id": "client", "uriOptions": model.uri(plan.application, plan.connect_ms, plan.heartbeat_ms),
              "observeEvents": ["commandStartedEvent", "serverDescriptionChangedEvent", "poolClearedEvent"]}
    if index != 2:
        client["useMultipleMongoses"] = False
    if suite == model.COMMAND and index == 0:
        client["observeEvents"].append(client["observeEvents"].pop(0))
    db = {"id": "database", "client": "client", "databaseName": model.DATABASE}
    coll = {"id": "collection", "database": "database", "collectionName": suite}
    entities = [{"client": client}, {"database": db}, {"collection": coll}]
    create = {"name": "createEntities", "object": "testRunner", "arguments": {"entities": entities}}
    return test, create


def fault(plan):
    settings = {"configureFailPoint": "failCommand", "mode": {"times": plan.times},
                "data": {"failCommands": ["hello", "isMaster"], "appName": plan.application, **dict(plan.action)}}
    return {"name": "failPoint", "object": "testRunner", "arguments": {"client": "setupClient", "failPoint": settings}}


def count_event(event, count, *, wait=False):
    return {"name": "waitForEvent" if wait else "assertEventCount", "object": "testRunner",
            "arguments": {"client": "client", "event": event, "count": count}}


UNKNOWN = {"serverDescriptionChangedEvent": {"newDescription": {"type": "Unknown"}}}
CLEAR = {"poolClearedEvent": {}}


def write(call):
    if not call.expect.fields["success"]:
        raise ValueError("expected successful recovery write")
    return {"name": "insertMany", "object": "collection", "arguments": {"documents": call.request["documents"]}}


def check_outcome(test, suite, plan):
    first, last = plan.steps[0], plan.steps[-1]
    private = first.request["collection"]
    if first.request["command"] != {"create": private} or last.request["collection"] != private:
        raise ValueError("wrong recovery collection")
    group, = test["expectEvents"]
    if group != {"client": "client", "eventType": "command", "events": group["events"]}:
        raise ValueError("unexpected monitor event scope")
    events = [e for s in plan.steps[1:-1] for e in s.expect.fields["events"]]
    for example, event in zip(group["events"], events, strict=True):
        expected = example["commandStartedEvent"]
        if (example != {"commandStartedEvent": {"command": expected["command"], "commandName": event["name"],
                                                "databaseName": event["database"]}}
                or expected["command"]["insert"] != suite):
            raise ValueError("unexpected monitored insert")
        asserted({**expected["command"], "insert": private}, event["command"], "insert", root=True)
    expected = {"collectionName": suite, "databaseName": last.request["database"], "documents": last.expect.fields["rows"]}
    if test["outcome"] != [expected]:
        raise ValueError("incomplete recovery outcome")


def audit(data, suite, index, plan):
    test, create = setup(data, suite, index, plan)
    activation, *writes, snapshot = plan.steps[4:-2]
    observations = snapshot.expect.fields
    checks = ["createEntities", "insertMany", "commandEvents", "readback"]
    if plan.times:
        single, = writes
        expected = [fault(plan), create, count_event(UNKNOWN, 1, wait=True), write(single)]
        if (activation.request["waitFor"] != "unknown" or activation.request["count"] != 1
                or activation.expect.fields["descriptions"].some != {"type": "Unknown"}
                or observations["descriptions"].some != {"type": "Standalone"}
                or len(observations["greetingFaults"]) != plan.times):
            raise ValueError("invalid initial failure and recovery")
        checks += ["faultPlacement", "waitForEvent"]
    else:
        first, second = writes
        delay = first.request["observeIntervalMS"]
        expected = [create, write(first), {"name": "wait", "object": "testRunner", "arguments": {"ms": delay}},
                    write(second), count_event(UNKNOWN, observations["unknownCount"]), count_event(CLEAR, 0)]
        if (first.expect.fields["elapsedMS"] != ElapsedMillis(delay)
                or len({x.name for x in observations["writeConnections"]}) != 1):
            raise ValueError("monitor interval or connection identity unobserved")
        checks += ["wait", "unknownCount"]
    if expected != test["operations"]:
        raise ValueError("unexpected recovery operations")
    check_outcome(test, suite, plan)
    return checks + pool_sites(expected)


def pool_sites(operations):
    """Record exactly which event assertions refer to a CMAP pool clear."""
    sites = ["poolClearAt" + str(i) for i, op in enumerate(operations)
             if op["arguments"].get("event") == CLEAR]
    return ["socketIdentity", *sites] if sites else []


def established(data, suite, index, plan):
    test, create = setup(data, suite, index, plan)
    first, second = (step for step in plan.steps if step.command == "insert")
    snapshot = plan.steps[-3].expect.fields
    expected = [create, write(first), fault(plan)]
    checks = ["createEntities", "insertMany", "commandEvents", "readback", "faultPlacement"]
    original, final = snapshot["writeConnections"]
    if suite == model.UNLIMITED:
        delay = first.request["observeIntervalMS"]
        expected += [{"name": "wait", "object": "testRunner", "arguments": {"ms": delay}}, write(second),
                     count_event(UNKNOWN, snapshot["unknownCount"]), count_event(CLEAR, 0)]
        if (original.name != final.name or first.expect.fields["elapsedMS"] != ElapsedMillis(delay)
                or snapshot["greetingFaults"].minimum != 1 or plan.connect_ms != 0):
            raise ValueError("invalid zero-timeout schedule")
        checks += ["wait", "unknownCount"]
    else:
        wait = plan.steps[7]
        if (wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
                or wait.expect.fields["descriptions"].some != {"type": "Unknown"}
                or original.name == final.name or not final.fresh or len(snapshot["greetingFaults"]) != plan.times):
            raise ValueError("missing recovery barrier or replacement connection")
        expected += [count_event(UNKNOWN, 1, wait=True), count_event(CLEAR, 1, wait=True), write(second)]
        checks.append("waitForEvent")
        if suite == model.COMMAND:
            expected += [count_event(UNKNOWN, snapshot["unknownCount"]), count_event(CLEAR, 1)]
            checks.append("unknownCount")
    if not plan.after_insert or test["operations"] != expected:
        raise ValueError("wrong established-monitor inputs")
    check_outcome(test, suite, plan)
    return checks + pool_sites(expected)


def handshakes(root):
    for suite, index in model.CASES:
        name = model.ROOT + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        plan = model.history(suite, index)
        yield {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
               "assertions": audit(data, suite, index, plan)}
    for suite, index in model.LATER:
        name = model.ROOT + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        plan = model.later(suite, index)
        yield {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
               "assertions": established(data, suite, index, plan)}
