"""Trace C driver SDAM examples to public pool observations."""

import json

from examples import asserted
from mongo80 import command_logs, heartbeat_modes, heartbeat_outage, topology_logs as journal
from mongo80 import topology_events as model
from mongo80.terms import Bind, IfPresent, Kind, Ref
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


def audit_log(raw, entry):
    calls = entry["calls"]
    if (set(raw) != {"level", "component", "data"} or raw["level"] != calls[command_logs.LEVEL].lower()
            or raw["component"] != calls[command_logs.COMPONENT]):
        raise ValueError("wrong topology log level or component")
    optional = set()
    fields = calls[command_logs.DATA].fields
    for key, expected in raw["data"].items():
        term = fields[key]
        if expected == {"$$exists": True}:
            if key in ("driverConnectionId", "serverConnectionId") and term == IfPresent(Kind.INTEGER):
                optional.add(key)
            elif not (term in (Kind.BOOLEAN, Kind.NONEMPTY, Kind.DOCUMENT)
                      or type(term) in (Bind, Ref) and term.kind is Kind.OBJECT_ID):
                raise ValueError("missing topology log field " + key)
        elif expected == {"$$type": "string"} and term is Kind.NONEMPTY:
            continue
        elif expected == {"$$type": ["int", "long"]} and term is Kind.POSITIVE:
            continue
        elif expected == {"$$type": ["double", "int", "long"]} and term is Kind.NONNEGATIVE_NUMBER:
            continue
        elif key == "reply" and type(expected) is dict and set(expected) == {"$$matchAsDocument"}:
            document = expected["$$matchAsDocument"]
            if set(document) != {"$$matchAsRoot"} or term is not Kind.NONEMPTY:
                raise ValueError("unreviewed topology reply")
            asserted(document["$$matchAsRoot"], entry["parsed"]["reply"], "heartbeat.reply", root=True)
        elif type(expected) is not str or expected != term:
            raise ValueError("unexpected topology log obligation " + key)
    return optional


def verify_logs(test, plan):
    group, = test["expectLogMessages"]
    final = plan.steps[-1]
    ignored = [{"level": "debug", "component": "topology", "data": {"message": m}}
               for m in final.request["ignoreMessages"]]
    extra = "prefixMessages" in final.request
    rows = final.expect.fields["logs"]
    if (group != {"client": "client", "ignoreMessages": ignored, "messages": group["messages"],
                  **({"ignoreExtraMessages": True} if extra else {})}
            or extra and len(rows) != final.request["prefixMessages"]):
        raise ValueError("different topology log scope")
    checks = ["topologyLogs"]
    for i, (raw, row) in enumerate(zip(group["messages"], rows, strict=True)):
        optional = audit_log(raw, row)
        if optional:
            checks.append("connectionIdPresence" + str(i))
    return checks


def logging_setup(data, name, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    setup = {"id": "setupClient"}
    if name == "sharded":
        setup["useMultipleMongoses"] = False
    if (set(data) != {"description", "schemaVersion", "runOnRequirements", "createEntities", "tests"}
            or gate["gate"] != "candidate" or gate["ordinary"] != [{"standalone": "single"}.get(name, name)]
            or data["createEntities"] != [{"client": setup}]
            or set(test) != {"description", "operations", "expectLogMessages"}):
        raise ValueError("unreviewed SDAM setup")
    return test


def logging_program(test, name, index, plan):
    target = "topologyDescriptionChangedEvent" if index == 0 else "serverHeartbeatSucceededEvent"
    client = {"id": "client", "observeLogMessages": {"topology": "debug"}, "observeEvents": [target]}
    if index == 0 and name == "sharded":
        client["useMultipleMongoses"] = True
    wait, = (step for step in plan.steps if "waitFor" in step.request)
    expected = [{"name": "createEntities", "object": "testRunner", "arguments": {"entities": [{"client": client}]}},
                {"name": "waitForEvent", "object": "testRunner", "arguments": {
                    "client": "client", "event": {target: {}}, "count": wait.request["count"]}}]
    field = "topologies" if index == 0 else "matchedBeats"
    checks = ["createEntities", "waitForEvent"]
    if index == 0 or name == "standalone":
        expected.append({"name": "close", "object": "client"})
        checks.append("close")
    if (expected != test["operations"] or wait.expect.fields[field].minimum != wait.request["count"]
            or plan.steps[-1].request["api"] != model.POOL + "destroy"):
        raise ValueError("unreviewed SDAM log operations")
    return checks + verify_logs(test, plan)


def logs(root):
    for name in model.PROFILES:
        suite = journal.ROOT + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        for i, program in enumerate((journal.lifecycle, journal.successful)):
            plan = program(name)
            test = logging_setup(data, name, i)
            yield {"suite": suite, "testIndex": i, "status": "checked", "history": plan.name,
                   "assertions": logging_program(test, name, i, plan)}
    for case in heartbeat_outage.CASES:
        suite = journal.ROOT + case.suite
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        test = logging_setup(data, case.suite, 2)
        plan, script = case.compile()
        events = ["serverHeartbeatFailedEvent"]
        if case.suite == "sharded":
            events.insert(0, "serverHeartbeatStartedEvent")
        client = {"id": "client", "observeLogMessages": {"topology": "debug"}, "observeEvents": events,
                  "uriOptions": {"appname": plan.application}}
        setup = {"configureFailPoint": "failCommand", "mode": "alwaysOn", "data": {
            "failCommands": ["hello", "isMaster"], "appName": plan.application, "closeConnection": True}}
        wait = plan.steps[-2]
        expected = [{"name": "createEntities", "object": "testRunner", "arguments": {"entities": [{"client": client}]}},
                    {"name": "failPoint", "object": "testRunner", "arguments": {
                        "client": "setupClient", "failPoint": setup}},
                    {"name": "waitForEvent", "object": "testRunner", "arguments": {
                        "client": "client", "event": {"serverHeartbeatFailedEvent": {}}, "count": wait.request["count"]}}]
        if (test["operations"] != expected or wait.request["waitFor"] != "failed"
                or wait.expect.fields["matchedBeats"].minimum != wait.request["count"] or script
                or case.hello() is not None):
            raise ValueError("unexpected heartbeat failure example")
        checks = ["createEntities", "faultPlacement", "waitForEvent", *verify_logs(test, plan)]
        yield {"suite": suite, "testIndex": 2, "status": "checked", "history": plan.name, "assertions": checks}
