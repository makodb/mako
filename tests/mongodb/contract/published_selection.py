"""Extract selection inputs and audit the published checks after model compilation."""

import json

from mongo80 import command_logs as log, selection_logs as model
from mongo80.terms import Bind, Contains, Kind, Ref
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


def inputs(data, name, i):
    test = data["tests"][i]
    profile = {"replica-set": "replicaset", "sharded": "sharded"}.get(name, "single")
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or gate["ordinary"] != [profile] or "initialData" in data
            or data["createEntities"] != entities(name)
            or set(test) - {"description", "operations", "expectLogMessages", "runOnRequirements"}):
        raise ValueError("unreviewed selection profile")
    wait, op = test["operations"]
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
    group, = test["expectLogMessages"]
    if set(group) != {"client", "messages"} or group["client"] != "client":
        raise ValueError("unreviewed selection log group")
    for raw, expected in zip(group["messages"], fields["logs"], strict=True):
        message(raw, expected)
    return ["descriptionChanged", "operationStatus", "selectionLogs"]


def extract(root):
    for name in model.PROFILES:
        suite = model.ROOT + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            if test["operations"][0]["name"] == "failPoint":
                continue
            vector = inputs(data, name, i)
            plan = model.published(vector)
            checked = audit(test, plan)
            yield vector, {"suite": suite, "testIndex": i, "status": "checked",
                           "history": plan.name, "assertions": checked}
