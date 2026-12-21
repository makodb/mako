"""Check all published GridFS retry schedules against their individual source assertions."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import grid_retries as model
from mongo80.terms import Binary, Long, check
from published_grid_ids import decode
from unified import eligible


DATABASE = "retryable-reads-tests"


def actors(index):
    client = {"id": "client" + index, "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}
    if index == "1":
        client["uriOptions"] = {"retryReads": False}
    db = {"id": "database" + index, "client": client["id"], "databaseName": DATABASE}
    return [{"client": client}, {"database": db}, {"bucket": {"id": "bucket" + index, "database": db["id"]}}]


def inputs(data, case, plan, lookup):
    test = data["tests"][case.index]
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"] or plan.profile != "replica"
            or data["createEntities"] != actors("0") or set(test) != {"description", "expectEvents", "operations"}):
        raise ValueError("unrecognized GridFS retry conditions")
    seeds = [s for s in plan.steps if "client.grid_seed" in s.rules]
    names = {}
    for item, step in zip(data["initialData"], seeds, strict=True):
        source = item["collectionName"]
        if item["databaseName"] != DATABASE or source not in ("fs.files", "fs.chunks") or source in names:
            raise ValueError("unexpected GridFS retry namespace")
        names[source] = step.request["collection"]
        check(decode(item["documents"]), step.request["documents"], {}, "initialData." + source)
    if len(names) != 2:
        raise ValueError("incomplete GridFS seed")
    prior = []
    checked = []
    owner = "0" if plan.retry_reads else "1"
    if owner == "1":
        prior.append({"object": "testRunner", "name": "createEntities", "arguments": {"entities": actors(owner)}})
        checked.append("retryDisabled")
    faults = lookup.request.get("findFaults", [])
    if faults:
        command = {"failCommands": ["find"]}
        command.update({"closeConnection": True} if faults[0] == "close" else {"errorCode": faults[0]})
        if faults != [faults[0]] * len(faults) or lookup.expect.fields["findFaultsApplied"] != faults:
            raise ValueError("missing or mixed GridFS retry conditions")
        fault = {"configureFailPoint": "failCommand", "mode": {"times": len(faults)}, "data": command}
        prior.append({"object": "testRunner", "name": "failPoint",
                      "arguments": {"client": "client" + owner, "failPoint": fault}})
        checked.append("interceptFind")
    *prefix, op = test["operations"]
    api = "downloadByName" if case.named else "download"
    args = lookup.request["filter"] if case.named else {"id": lookup.request["id"]}
    if (prior != prefix or op["name"] != api or op["object"] != "bucket" + owner
            or decode(op["arguments"]) != args):
        raise ValueError("unrecognized GridFS retry operation")
    return checked, op, names, "client" + owner


def audit(case, data):
    plan, offset = case.compile()
    lookup = plan.steps[offset]
    checks, op, names, owner = inputs(data, case, plan, lookup)
    calls = plan.steps[offset:]
    group, = data["tests"][case.index]["expectEvents"]
    if set(group) != {"client", "events"} or group["client"] != owner:
        raise ValueError("unexpected download observer")
    events = [e for call in calls for e in call.expect.fields["events"]]
    for published, event in zip(group["events"], events, strict=True):
        item = deepcopy(published["commandStartedEvent"])
        if (set(published) != {"commandStartedEvent"} or set(item) != {"databaseName", "command"}
                or item["databaseName"] != DATABASE or event["database"] != "contract" or event["name"] != "find"):
            raise ValueError("unknown GridFS event")
        query = decode(item["command"])
        query["find"] = names[query["find"]]
        implies(query, event["command"], plan.name + ".find")
    checks.append("commandEvents")
    common = {"arguments", "name", "object"}
    if "expectError" in op:
        if (set(op) != common | {"expectError"} or op["expectError"] != {"isError": True}
                or lookup.expect.fields["success"] is not False or "error" not in lookup.expect.fields
                or len(calls) != 2):
            raise ValueError("missing GridFS terminal error")
        checks.append("composedError" if case.named else "downloadError")
    else:
        for call in calls:
            require_success(call)
        values = [s.expect.fields for s in calls if "count" in s.expect.fields]
        if (set(op) != common | {"expectResult"} or not values or values[-1]["count"] != Long(0)
                or any(type(v["data"]) is not Binary or v["data"].subtype != 0
                       or v["count"] != Long(len(v["data"].data)) for v in values)):
            raise ValueError("missing GridFS byte counts or EOF")
        result = b"".join(v["data"].data for v in values)
        if op["expectResult"] != {"$$matchesHexBytes": result.hex()}:
            raise ValueError("published GridFS bytes disagree with chunks")
        checks.append("composedBytes" if case.named else "downloadBytes")
    return {"suite": case.suite, "testIndex": case.index, "status": "checked",
            "history": plan.name, "assertions": checks}


def extract(root):
    suites = {}
    for case in model.cases():
        if case.suite not in suites:
            suites[case.suite] = json.loads((root / "src/libmongoc/tests/json" / (case.suite + ".json")).read_text())
        yield audit(case, suites[case.suite])
