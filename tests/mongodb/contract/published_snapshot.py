"""Bind each source operation to a modeled call before checking assertions."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import snapshot_programs as model
from mongo80.client import PublishedCall
from mongo80.terms import Bag, Ref, TextIncludes, check
from unified import eligible


def inputs(data, test, i):
    client, database, collection, *sessions = data["createEntities"]
    source, = data["initialData"]
    if (client != {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"],
                              "ignoreCommandMonitoringEvents": ["findAndModify", "insert", "update"]}}
            or database != {"database": {"id": "database0", "client": "client0", "databaseName": source["databaseName"]}}
            or collection != {"collection": {"id": "collection0", "database": "database0",
                                             "collectionName": source["collectionName"],
                                             "collectionOptions": {"writeConcern": model.MAJORITY}}}
            or sessions != [{"session": {"id": name, "client": "client0", "sessionOptions": {"snapshot": True}}}
                            for name in ("session0", "session1")]):
        raise ValueError("unrecognized snapshot entity graph")
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("unreviewed snapshot guard")
    steps = []
    for op in test["operations"]:
        name = op["name"]
        obj = {"startTransaction": "session0", "getSnapshotTime": "session0", "createEntities": "testRunner"}
        if (set(op) - {"name", "object", "arguments", "expectResult", "expectError", "saveResultAsEntity"}
                or op["object"] != obj.get(name, "collection0")
                or op.get("saveResultAsEntity") != ("savedSnapshotTime" if name == "getSnapshotTime" else None)):
            raise ValueError("unknown snapshot operation metadata")
        steps.append({"name": name, "arguments": op.get("arguments", {})})
    return {"testIndex": i, "documents": source["documents"], "steps": steps}


def outcome(op, step):
    name = op["name"]
    fields = step.expect.fields
    if "expectError" in op:
        message = fields["error"].fields["message"]
        if (name != "startTransaction" or fields["success"] is not False
                or fields["error"].fields["invalidState"] is not True or type(message) is not TextIncludes
                or op["expectError"] != {"isError": True, "isClientError": True, "errorContains": model.MESSAGE}
                or model.MESSAGE not in message.fragments):
            raise ValueError("missing local snapshot transaction error")
        return "transactionError"
    require_success(step)
    if "expectResult" not in op:
        return "operationStatus"
    if name in ("find", "aggregate"):
        actual = fields["rows"]
    elif name == "countDocuments":
        actual = fields["count"]
    elif name == "distinct":
        actual = fields["reply"].fields["values"]
    elif name == "findOneAndUpdate":
        actual = fields["reply"].fields["value"]
    else:
        raise ValueError("unexpected snapshot result")
    implies(op["expectResult"], actual, name + ".result")
    if type(actual) is Bag and len(actual.members) > 1:
        if type(step) is not PublishedCall or step.example_rule != model.EXAMPLE:
            raise ValueError("missing ordered example")
        exact = step.example.fields
        ordered = exact["rows"] if name == "find" else exact["reply"].fields["values"]
        check(op["expectResult"], ordered, {}, "ordered example")
        return "publishedOrder"
    return "results"


def events(source, test, plan, offsets):
    if "expectEvents" not in test:
        return []
    group, = test["expectEvents"]
    if set(group) != {"client", "events"} or group["client"] != "client0":
        raise ValueError("unknown snapshot observer")
    saved = None
    observed = []
    for offset in offsets:
        step = plan.steps[offset]
        if "saveSnapshotTime" in step.request:
            saved = step.expect.fields["time"]
        observed.extend((e, saved) for e in step.expect.fields["events"]
                        if e["name"] not in ("findAndModify", "insert", "update"))
    for raw, (event, saved) in zip(group["events"], observed, strict=True):
        started = deepcopy(raw["commandStartedEvent"])
        cmd = started["command"]
        name = event["name"]
        pattern = event["command"]
        if (set(raw) != {"commandStartedEvent"} or set(started) - {"command", "databaseName", "commandName"}
                or started.get("commandName", name) != name or event["database"] != "contract"
                or started.get("databaseName", source["databaseName"]) != source["databaseName"]
                or cmd[name] != source["collectionName"]):
            raise ValueError("unexpected snapshot observer namespace")
        cmd[name] = pattern.fields[name]
        concern = cmd["readConcern"]
        at = concern.get("atClusterTime")
        if at in ({"$$matchesEntity": "savedSnapshotTime"}, {"$$exists": True}):
            pinned = pattern.fields["readConcern"]["atClusterTime"]
            if type(pinned) is not Ref or ("$$matchesEntity" in at and pinned != saved):
                raise ValueError("snapshot time is unbound or from another session")
            concern.pop("atClusterTime")
        implies(cmd, pattern, plan.name + "." + name)
    return ["commandEvents"]


def extract(root):
    data = json.loads((root / "src/libmongoc/tests/json" / (model.SUITE + ".json")).read_text())
    source, = data["initialData"]
    for i, test in enumerate(data["tests"]):
        item = inputs(data, test, i)
        plan, offsets = model.compile_program(item)
        checks = [outcome(op, plan.steps[k]) for op, k in zip(test["operations"], offsets, strict=True)]
        checks = [f"publishedOrder/{pos}" if label == "publishedOrder" else label
                  for pos, label in enumerate(checks)]
        checks += events(source, test, plan, offsets)
        yield item, {"suite": model.SUITE, "testIndex": i, "status": "checked", "history": plan.name,
                     "assertions": list(dict.fromkeys(checks))}
