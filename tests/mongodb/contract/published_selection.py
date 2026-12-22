"""Extract selection inputs and audit the published checks after model compilation."""

import json

from mongo80 import command_logs as log, selection_logs as model, selection_outage
from mongo80 import ordinary_connection
from mongo80.terms import Bind, Contains, Kind, Ref, TextIncludes
from unified import eligible


def entities(name):
    uri = dict(model.URI)
    if name != "replica-set":
        uri["appName"] = model.APPLICATION
    client = {"id": "client", "uriOptions": uri, "observeLogMessages": {"serverSelection": "debug"},
              "observeEvents": ["serverDescriptionChangedEvent", "topologyDescriptionChangedEvent"]}
    if name == "sharded":
        client["useMultipleMongoses"] = False
    items = [{"client": client}, {"database": {"client": "client", "id": "database",
                                               "databaseName": "logging-tests"}},
             {"collection": {"database": "database", "id": "collection", "collectionName": "server-selection"}},
             {"client": {"id": "failPointClient"}}]
    if name == "sharded":
        items[-1]["client"]["useMultipleMongoses"] = False
    if name == "replica-set":
        items.append({"collection": {"database": "database", "id": "unsatisfiableRPColl",
                                     "collectionName": "unsatisfiableRPColl",
                                     "collectionOptions": {"readPreference": model.PREF}}})
    return items


def profile(data, name, i):
    test = data["tests"][i]
    profile = {"replica-set": "replicaset", "sharded": "sharded"}.get(name, "single")
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or gate["ordinary"] != [profile] or "initialData" in data
            or data["createEntities"] != entities(name)
            or set(test) - {"description", "operations", "expectLogMessages", "runOnRequirements"}):
        raise ValueError("unreviewed selection profile")


def inputs(data, name, i):
    profile(data, name, i)
    wait, op = data["tests"][i]["operations"]
    args = wait["arguments"]
    if (wait != {"name": "waitForEvent", "object": "testRunner",
                 "arguments": {"client": "client", "event": {"topologyDescriptionChangedEvent": {}},
                               "count": args["count"]}} or type(args["count"]) is not int):
        raise ValueError("unreviewed topology wait")
    target = {"find": "unsatisfiableRPColl", "clientBulkWrite": "client"}.get(op["name"], "collection")
    if op["object"] != target or set(op) - {"name", "arguments", "object", "expectError"}:
        raise ValueError("unreviewed selection operation")
    vector = {"suite": name, "testIndex": i, "count": args["count"],
              "operation": {"name": op["name"], "arguments": op["arguments"]}}
    if target == "unsatisfiableRPColl":
        options = data["createEntities"][-1]["collection"]["collectionOptions"]
        vector["preference"] = options["readPreference"]
    return vector


def message(raw, logged):
    calls = logged["calls"]
    level = {"Debug": "debug", "Informational": "info"}[calls[log.LEVEL]]
    if (set(raw) != {"level", "component", "data"} or raw["level"] != level
            or raw["component"] != calls[log.COMPONENT]):
        raise ValueError("wrong selection component or level")
    fields = calls[log.DATA].fields
    for key, value in raw["data"].items():
        term = fields[key]
        if value == {"$$exists": True} and (term in (Kind.DOCUMENT, Kind.NONEMPTY) or type(term) is Contains):
            continue
        if value == {"$$type": "string"} and term is Kind.NONEMPTY:
            continue
        if value == {"$$type": ["int", "long"]} and (
                term in (Kind.POSITIVE, Kind.COUNTER) or type(term) in (Bind, Ref) and term.kind is Kind.INT64):
            continue
        if type(value) is not str or value != term:
            raise ValueError("unproved selection log field " + key)


def messages(test, fields):
    group, = test["expectLogMessages"]
    if set(group) != {"client", "messages"} or group["client"] != "client":
        raise ValueError("unreviewed selection log group")
    for raw, expected in zip(group["messages"], fields["logs"], strict=True):
        message(raw, expected)


def audit(test, plan):
    pop, = (s for s in plan.steps if s.request["api"] == model.POOL + "pop")
    if pop.expect.fields["topologies"].minimum != test["operations"][-2]["arguments"]["count"]:
        raise ValueError("wrong discovery count")
    call, = (s for s in plan.steps if s.expect.fields["logs"])
    fields = call.expect.fields
    op = test["operations"][-1]
    if "expectError" in op:
        if (op["expectError"] != {"isClientError": True} or fields["success"] is not False
                or fields["error"].fields["selectionFailure"] is not True or fields["events"]):
            raise ValueError("missing selection error")
    elif fields.get("success") is not True and fields.get("server") is not Kind.POSITIVE:
        raise ValueError("missing selection success")
    messages(test, fields)
    return ["descriptionChanged", "operationStatus", "selectionLogs"]


def outage(data, case):
    profile(data, case.suite, case.index)
    test = data["tests"][case.index]
    fault, wait, op = test["operations"]
    plan, script = case.compile()
    pop, = (s for s in plan.steps if s.request["api"] == model.POOL + "pop")
    change = {"serverDescriptionChangedEvent": {"newDescription": {"type": "Unknown"}}}
    commands = {"failCommands": ["hello", "ismaster"], "appName": plan.application, "closeConnection": True}
    disconnect = {"configureFailPoint": "failCommand", "mode": "alwaysOn", "data": commands}
    if (script or case.hello() is not None or fault != {"name": "failPoint", "object": "testRunner",
            "arguments": {"client": "failPointClient", "failPoint": disconnect}}):
        raise ValueError("unreviewed unreachable server setup")
    if (wait != {"name": "waitForEvent", "object": "testRunner",
                 "arguments": {"client": "client", "event": change, "count": 1}}
            or pop.request["waitFor"] != "unknown" or pop.request["count"] != 1
            or pop.expect.fields["descriptions"].some != {"type": "Unknown"}):
        raise ValueError("unreviewed server wait")
    target = "client" if case.method == "clientBulkWrite" else "collection"
    call, = (s for s in plan.steps if s.expect.fields["logs"])
    fields = call.expect.fields
    if (op != {"object": target, "name": case.method, "arguments": case.arguments(),
               "expectError": {"isClientError": True}} or fields["events"]):
        raise ValueError("unexpected operation during selection failure")
    if case.method == "bulkWrite":
        if fields["server"] != 0 or fields["selectionFailure"] is not True:
            raise ValueError("bulk selection result")
    else:
        key = "exception" if target == "client" else "error"
        if fields["success"] is not False or fields[key].fields["selectionFailure"] is not True:
            raise ValueError("missing selection error")
    messages(test, fields)
    return {"suite": model.ROOT + case.suite, "testIndex": case.index, "status": "checked", "history": plan.name,
            "assertions": ["descriptionChanged", "operationStatus", "selectionLogs", "faultPlacement"]}


def extract(root):
    peers = {(case.suite, case.index): case for case in selection_outage.CASES}
    for name in model.PROFILES:
        suite = model.ROOT + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            if test["operations"][0]["name"] == "failPoint":
                yield None, outage(data, peers.pop((name, i)))
                continue
            vector = inputs(data, name, i)
            plan = model.published(vector)
            checked = audit(test, plan)
            yield vector, {"suite": suite, "testIndex": i, "status": "checked",
                           "history": plan.name, "assertions": checked}
    if peers:
        raise ValueError("missing unreachable server examples")


def ordinary(root):
    suite = ordinary_connection.SUITE
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    entities = []
    for enabled in (True, False):
        prefix = "lb" + str(enabled)
        client = {"id": prefix + "Client", "uriOptions": {"loadBalanced": enabled}}
        if enabled:
            client["useMultipleMongoses"] = False
        db = {"id": prefix + "Database", "client": client["id"], "databaseName": ordinary_connection.DATABASES[enabled]}
        entities.extend([{"client": client}, {"database": db}])
    if (data["createEntities"] != entities or "initialData" in data or len(data["tests"]) != 2
            or any(type(e["client"]["uriOptions"]["loadBalanced"]) is not bool
                   for e in data["createEntities"] if "client" in e)):
        raise ValueError("unreviewed load balancing entities")
    for index, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        if set(test) != {"description", "operations"} or gate["ordinary"] != ["sharded", "single"]:
            raise ValueError("unexpected topology for load balancing option")
        enabled = index == 0
        primary, router = [p for p in ordinary_connection.histories() if p.load_balanced is enabled]
        if primary.steps != router.steps or (primary.profile, router.profile) != ("standalone", "router"):
            raise ValueError("incomplete ordinary connection mapping")
        step, = primary.steps
        operation = {"name": "runCommand", "object": entities[index * 2 + 1]["database"]["id"],
                     "arguments": {"commandName": "ping", "command": step.request["command"]}}
        fields = step.expect.fields
        if enabled:
            reason = fields["error"].fields["message"]
            if type(reason) is not TextIncludes or len(reason.fragments) != 1 or fields["events"]:
                raise ValueError("unconstrained load balancing error")
            operation["expectError"] = {"errorContains": reason.fragments[0]}
        if (test["operations"] != [operation] or fields["success"] is not (not enabled)
                or step.request["database"] != entities[index * 2 + 1]["database"]["databaseName"]):
            raise ValueError("unexpected load balancing operation")
        yield {"suite": suite, "testIndex": index, "status": "checked", "history": primary.name,
               "assertions": ["errorContains" if enabled else "operationStatus"]}
