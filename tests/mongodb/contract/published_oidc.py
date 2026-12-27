"""Reconstruct six conditional OIDC cases from the driver-side contracts."""

import json

from mongo80 import oidc as model
from mongo80.terms import Number


FILE = "auth/unified/mongodb-oidc-no-retry"
GUARD = [{"auth": True, "minServerVersion": "7.0", "authMechanism": model.LOGIN, "serverless": "forbid"}]
EVENTS = {"started": "commandStartedEvent", "failed": "commandFailedEvent", "succeeded": "commandSucceededEvent"}
OPTIONS = {"authMechanism": model.LOGIN, "authMechanismProperties": {"$$placeholder": 1},
           "retryReads": False, "retryWrites": False, "appName": model.APP}
ENTITIES = [{"client": {"id": "failPointClient", "useMultipleMongoses": False}},
            {"client": {"id": "client0", "uriOptions": OPTIONS,
                        "observeEvents": [EVENTS[x] for x in ("started", "succeeded", "failed")]}},
            {"database": {"id": "database0", "client": "client0", "databaseName": model.DB}},
            {"collection": {"id": "collection0", "database": "database0", "collectionName": model.COLL}}]
DOCUMENT = {"schemaVersion": "1.19", "runOnRequirements": GUARD, "createEntities": ENTITIES,
            "initialData": [{"databaseName": model.DB, "collectionName": model.COLL, "documents": []}]}


def exact(left, right):
    if json.dumps(left, sort_keys=True) != json.dumps(right, sort_keys=True):
        raise ValueError("OIDC test differs from protocol program")


def tags(i):
    labels = ["machineCallback", "oidcProtocol", "retryDisabled", "applicationResult"]
    if i >= 2:
        labels.append("serverInstallation")
    if i != 5:
        labels.append("commandEvents")
    return labels


def projection(plan):
    operations, events = [], []
    test = {"operations": operations}
    for call in plan.steps:
        req = call.request
        if "oidcCheck" not in req:
            continue
        if "oidcControl" in req:
            args = {"client": "failPointClient", "failPoint": req["oidcControl"]}
            operations.append({"name": "failPoint", "object": "testRunner", "arguments": args})
        fields = call.expect.fields
        read = call.command == "find"
        arg = "filter" if read else "document"
        op = {"object": "collection0", "name": "find" if read else "insertOne", "arguments": {arg: req[arg]}}
        if not fields["success"]:
            error = fields["error"].fields
            op["expectError"] = {"isClientError": True} if error.get("streamSocket") else {"errorCode": error["code"]}
        elif read:
            op["expectResult"] = fields["rows"]
        elif fields["reply"].fields["insertedCount"] != Number(1, True):
            raise ValueError("missing write acknowledgment")
        operations.append(op)
        starts = list(fields["events"])
        for phase in fields["oidcAttempts"]:
            kind = EVENTS[phase.fields["phase"]]
            value = {"commandName": phase.fields["commandName"]}
            if kind == "commandStartedEvent":
                event = starts.pop(0)
                if event["name"] != value["commandName"] or event["database"] != model.DB:
                    raise ValueError("wrong command start")
                value = {"command": event["command"].fields}
            events.append({kind: value})
        if starts:
            raise ValueError("unconsumed starts")
    if events:
        test["expectEvents"] = [{"client": "client0", "events": events}]
    return test


def extract(root):
    data = json.loads((root / "src/libmongoc/tests/json" / (FILE + ".json")).read_bytes())
    exact({k: v for k, v in data.items() if k not in ("description", "tests")}, DOCUMENT)
    for plan, test in zip(model.published(), data["tests"], strict=True):
        exact({k: v for k, v in test.items() if k != "description"}, projection(plan))
        yield {"suite": FILE, "testIndex": plan.index, "history": plan.name,
               "status": "checked", "assertions": tags(plan.index)}


def selected(row):
    return row.get("suite") == FILE + ".json"


def linked(row):
    i = row["testIndex"]
    plan = model.program(i)
    if (not selected(row) or row.get("gate") != "conditional" or row.get("ordinary") != []
            or row.get("testRequirements") is not None or row.get("history") != plan.name
            or row.get("checked") != tags(i)
            or row.get("topologies") != ["load-balanced", "replicaset", "sharded", "single"]):
        raise ValueError("wrong OIDC source or requirement")
    exact(row.get("fileRequirements"), GUARD)
    exact(row.get("operations"), [x["name"] for x in projection(plan)["operations"]])
    return plan


def disposition(row, site):
    plan = linked(row)
    test = projection(plan)
    base = f"/tests/{plan.index}"
    expected = {}
    for j, op in enumerate(test["operations"]):
        kind = "result" if "expectResult" in op else "error" if "expectError" in op else "success"
        suffix = {"result": "/expectResult", "error": "/expectError", "success": ""}[kind]
        expected[f"{base}/operations/{j}" + suffix] = (kind, op["name"])
    events = test.get("expectEvents", [{"events": []}])[0]["events"]
    if events:
        group = base + "/expectEvents/0"
        expected[group] = ("eventGroups", "client0")
        for j, event in enumerate(events):
            expected[f"{group}/events/{j}"] = ("events", next(iter(event)))
    kind, subject = site["kind"], site["subject"]
    if (expected.get(site["path"]) != (kind, subject)
            or kind in ("events", "eventGroups") and site.get("channel") != "command"
            or kind == "eventGroups" and (site.get("count") != len(events) or site.get("ignoreExtra") is not False)):
        raise ValueError("unreviewed OIDC assertion")
    return "modeled", "serverInstallation" if subject == "failPoint" else "oidcProtocol/" + kind
