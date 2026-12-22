"""Trace C driver SDAM examples to public pool observations."""

import json

from examples import asserted
from mongo80 import heartbeat_modes
from mongo80 import topology_events as model
from unified import eligible


def lifecycle_event(raw, row):
    if model.FIRST in row:
        if raw != {"topologyOpeningEvent": {}}:
            raise ValueError("unexpected topology opening")
    elif model.LAST in row:
        if raw != {"topologyClosedEvent": {}}:
            raise ValueError("unexpected topology closure")
    else:
        if set(raw) != {"topologyDescriptionChangedEvent"}:
            raise ValueError("missing topology change")
        expected = raw["topologyDescriptionChangedEvent"]
        if not expected:
            return
        if expected != {"previousDescription": {"type": row[model.CHANGE + "previous_description"]},
                        "newDescription": {"type": row[model.CHANGE + "new_description"]}}:
            raise ValueError("wrong topology transition")


def lifecycle(data, name, plan):
    test, = data["tests"]
    gate = eligible(data, test)
    if (gate["ordinary"] != [{"standalone": "single"}.get(name, name)] or gate["gate"] != "candidate"
            or set(data) != {"description", "schemaVersion", "runOnRequirements", "tests"}
            or set(test) != {"description", "operations", "expectEvents"}):
        raise ValueError("unreviewed topology lifecycle")
    client = {"id": "client", "observeEvents": [
        "topologyDescriptionChangedEvent", "topologyOpeningEvent", "topologyClosedEvent"]}
    if name == "sharded":
        client["useMultipleMongoses"] = True
    init, wait, close = test["operations"]
    callbacks, pop, push, destroy = plan.steps[2:]
    if (init != {"name": "createEntities", "object": "testRunner", "arguments": {"entities": [{"client": client}]}}
            or callbacks.request.get("observeLifecycle") is not True or plan.direct is not False):
        raise ValueError("missing lifecycle observer")
    count = pop.expect.fields["topologies"].minimum
    if (pop.request["count"] != count or wait != {"name": "waitForEvent", "object": "testRunner",
            "arguments": {"client": "client", "event": {"topologyDescriptionChangedEvent": {}}, "count": count}}):
        raise ValueError("wrong topology change count")
    if (close != {"name": "close", "object": "client"} or push.request["api"] != model.POOL + "push"
            or destroy.request["api"] != model.POOL + "destroy"):
        raise ValueError("missing topology closure")
    group, = test["expectEvents"]
    if group != {"client": "client", "eventType": "sdam", "ignoreExtraEvents": False, "events": group["events"]}:
        raise ValueError("unexpected topology event options")
    for event, row in zip(group["events"], destroy.expect.fields["discovery"], strict=True):
        lifecycle_event(event, row)
    return ["createEntities", "waitForEvent", "close", "topologyEvents"]


def lifecycles(root):
    for name in model.PROFILES:
        suite = model.ROOT + name + model.LIFECYCLE
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        plan = model.history(name)
        yield {"suite": suite, "testIndex": 0, "status": "checked", "history": plan.name,
               "assertions": lifecycle(data, name, plan)}


def monitor(test, plan):
    wait = plan.steps[-2]
    options = {"serverMonitoringMode": plan.mode}
    if plan.heartbeat_ms is not None:
        options["heartbeatFrequencyMS"] = plan.heartbeat_ms
    timed = heartbeat_modes.INTERVAL in wait.rules
    events = ["serverHeartbeatStartedEvent", "serverHeartbeatSucceededEvent"]
    if not timed:
        events.append("serverHeartbeatFailedEvent")
    client = {"id": "client", "uriOptions": options, "useMultipleMongoses": False, "observeEvents": events}
    database = {"id": "db", "client": "client", "databaseName": heartbeat_modes.DATABASE}
    create = {"name": "createEntities", "object": "testRunner",
              "arguments": {"entities": [{"client": client}, {"database": database}]}}
    expected = [create]
    checks = ["createEntities", "waitForEvent"]
    if not timed:
        ping = plan.steps[4]
        entry = test["operations"][1]
        asserted(entry["expectResult"], ping.expect.fields["reply"], "ping", root=True)
        expected.append({"name": "runCommand", "object": "db", "expectResult": entry["expectResult"],
                         "arguments": {"commandName": "ping", "command": ping.request["command"]}})
        checks.append("commandResult")
    target = {"started": events[0], "succeeded": events[1]}[wait.request["waitFor"]]
    expected.append({"name": "waitForEvent", "object": "testRunner",
                     "arguments": {"client": "client", "event": {target: {}}, "count": wait.request["count"]}})
    fields = wait.expect.fields
    if timed:
        if (fields["elapsedMS"].minimum != wait.request["waitMS"] or "expectEvents" in test):
            raise ValueError("unexpected poll interval assertions")
        expected.extend([{"name": "wait", "object": "testRunner", "arguments": {"ms": fields["elapsedMS"].minimum}},
                         {"name": "assertEventCount", "object": "testRunner", "arguments": {
                             "client": "client", "event": {events[0]: {}}, "count": fields["heartbeatStarts"]}}])
        checks.extend(["wait", "assertEventCount"])
    else:
        kinds = {heartbeat_modes.START: events[0], heartbeat_modes.SUCCESS: events[1]}
        observed = []
        for item in fields["discovery"]:
            (key, value), = item.items()
            observed.append({kinds[key]: {"awaited": value}})
        if (len(observed) != wait.request["prefix"] or test["expectEvents"] != [
                {"client": "client", "eventType": "sdam", "ignoreExtraEvents": True, "events": observed}]):
            raise ValueError("unexpected heartbeat prefix")
        checks.append("heartbeatEvents")
    if set(test) - {"description", "operations", "expectEvents", "runOnRequirements"} or test["operations"] != expected:
        raise ValueError("unreviewed monitoring mode operations")
    return checks


def modes(root):
    suite = heartbeat_modes.SUITE
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    if set(data) != {"description", "schemaVersion", "runOnRequirements", "tests"}:
        raise ValueError("unreviewed monitoring mode entities")
    for index, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        if index in (1, 3) and gate["gate"] == "other-version":
            continue
        if gate["gate"] != "candidate" or "single" not in gate["ordinary"]:
            raise ValueError("unreviewed monitoring profile")
        plan = heartbeat_modes.history(index)
        yield {"suite": suite, "testIndex": index, "status": "checked", "history": plan.name,
               "assertions": monitor(test, plan)}
