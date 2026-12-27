"""Pin the published equal-period election separately from the manual case."""

import json

from examples import asserted
from mongo80 import primary_change as model, replica
from mongo80.terms import Bind, DifferentFrom, Ref
from unified import eligible


def audit(data, plan):
    test, = data["tests"]
    gate = eligible(data, test)
    if (set(data) != {"description", "schemaVersion", "runOnRequirements", "createEntities", "initialData", "tests"}
            or set(test) != {"description", "operations", "expectEvents", "outcome"}
            or gate["gate"] != "candidate" or gate["ordinary"] != ["replicaset"] or plan.profile != replica.VOTERS):
        raise ValueError("unreviewed election profile")
    first, _, _, _, _, before, record, release, step_down, wait, after, _, _, last = plan.steps
    name = "test-replSetStepDown"
    namespace = {"collectionName": name, "databaseName": model.DATABASE}
    setup = [{"client": {"id": "setupClient"}},
             {"database": {"id": "adminDatabase", "client": "setupClient", "databaseName": "admin"}}]
    if (data["createEntities"] != setup or data["initialData"] != [{**namespace, "documents": first.request["documents"]}]
            or test["outcome"] != [{**namespace, "documents": last.expect.fields["rows"]}]):
        raise ValueError("unreviewed election collection")
    opts = {"appname": plan.application, "heartbeatFrequencyMS": plan.heartbeat_ms,
            "serverSelectionTimeoutMS": plan.selection_ms, "w": "majority"}
    entities = [{"client": {"id": "client", "observeEvents": ["poolClearedEvent", "commandStartedEvent"],
                            "uriOptions": opts}},
                {"database": {"id": "database", "client": "client", "databaseName": model.DATABASE}},
                {"collection": {"id": "collection", "database": "database", "collectionName": name}}]

    def runner(op, **args):
        return {"name": op, "object": "testRunner", "arguments": args}

    def administrative(call):
        if (not call.request["electionControl"] or call.request["database"] != "admin"
                or not call.expect.fields["success"]):
            raise ValueError("wrong administrator")
        args = {"commandName": call.command, "command": call.request["command"]}
        if call.request["secondary"]:
            args["readPreference"] = {"mode": "secondary"}
        return {"name": "runCommand", "object": "adminDatabase", "arguments": args}

    def insert(call):
        if not call.expect.fields["success"]:
            raise ValueError("missing majority insert")
        return {"name": "insertMany", "object": "collection", "arguments": {"documents": call.request["documents"]}}

    snapshot = record.expect.fields["primary"]
    target = wait.expect.fields["primary"]
    if (not record.request["recordPrimary"] or wait.request["waitFor"] != "primaryChange"
            or model.PUBLISHED not in step_down.rules or snapshot["type"] != target["type"]
            or target["id"].kind != DifferentFrom(snapshot["id"]) or snapshot["id"].name == target["id"].name):
        raise ValueError("missing named primary transition")
    expected = [runner("createEntities", entities=entities), insert(before),
                runner("recordTopologyDescription", client="client", id="topologyDescription"),
                runner("assertTopologyType", topologyDescription="topologyDescription", topologyType=snapshot["type"]),
                administrative(release), administrative(step_down),
                runner("waitForPrimaryChange", client="client", priorTopologyDescription="topologyDescription",
                       timeoutMS=wait.request["timeoutMS"]),
                insert(after), runner("assertEventCount", client="client", count=0, event={"poolClearedEvent": {}})]
    if test["operations"] != expected:
        raise ValueError("unreviewed election operations")

    group, = test["expectEvents"]
    if group != {"client": "client", "eventType": "command", "events": group["events"]}:
        raise ValueError("unexpected election monitor")
    for item, call, key, cls in zip(group["events"], (before, after), (snapshot, target), (Bind, Ref), strict=True):
        event, = call.expect.fields["events"]
        command = item["commandStartedEvent"]["command"]
        if (item != {"commandStartedEvent": {"command": command, "commandName": event["name"],
                                             "databaseName": event["database"]}}
                or command["insert"] != name or type(event["serverId"]) is not cls
                or event["serverId"].name != key["id"].name or event["command"].fields["writeConcern"].fields != {"w": "majority"}):
            raise ValueError("unexpected election write event")
        asserted({**command, "insert": first.request["collection"]}, event["command"], "insert", root=True)
    return ["createEntities", "insertMany", "recordTopologyDescription", "assertTopologyType", "runCommand",
            "waitForPrimaryChange", "commandEvents", "readback"]


def extract(root):
    data = json.loads((root / "src/libmongoc/tests/json" / (model.SUITE + ".json")).read_text())
    plan = model.history(30)
    yield {"suite": model.SUITE, "testIndex": 0, "status": "checked", "history": plan.name,
           "assertions": audit(data, plan)}
