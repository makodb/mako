"""Translate published change-stream inputs and audit observers afterward."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import watch_programs as model
from mongo80.terms import Bind, Contains, Kind, Ref
from unified import eligible


DB, COLL, STREAM = "database0", "collection0", "changeStream0"


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    actors = {next(iter(e.values()))["id"]: e for e in data["createEntities"]}
    client = {"id": "client0", "useMultipleMongoses": False}
    if suite == model.BASE:
        client.update(observeEvents=["commandStartedEvent"], ignoreCommandMonitoringEvents=["killCursors"])
    if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
            or len(actors) != len(data["createEntities"])
            or actors["client0"] != {"client": client}
            or actors[DB] != {"database": {"id": DB, "client": "client0", "databaseName": DB}}
            or actors[COLL] != {"collection": {"id": COLL, "database": DB, "collectionName": COLL}}
            or set(test) - {"description", "operations", "expectEvents", "runOnRequirements"}
            or data["initialData"] != [{"databaseName": DB, "collectionName": COLL, "documents": []}]):
        raise ValueError("unreviewed change-stream scope")
    steps = []
    for op in test["operations"]:
        name = op["name"]
        keys = {"name", "object"}
        if name == "createChangeStream":
            if op["object"] != COLL or op["saveResultAsEntity"] != STREAM:
                raise ValueError("unrecognized watch or handle")
            keys.update(("arguments", "saveResultAsEntity"))
        elif name == "insertOne" and op["object"] == COLL:
            keys.add("arguments")
        elif name == "iterateUntilDocumentOrError" and op["object"] == STREAM:
            if "expectResult" in op:
                keys.add("expectResult")
        else:
            raise ValueError("unsupported watch operation")
        if set(op) != keys:
            raise ValueError("unknown watch operation field")
        steps.append({"name": name, "arguments": op.get("arguments", {})})
    return {"suite": suite, "testIndex": index, "steps": steps}


def event_fields(published, modeled, coll):
    values = deepcopy(published)
    fields = modeled.fields if type(modeled) is Contains else modeled
    if ns := values.get("ns"):
        if "db" in ns:
            if ns["db"] != DB:
                raise ValueError("wrong change database")
            ns["db"] = "contract"
        if "coll" in ns:
            if ns["coll"] != COLL:
                raise ValueError("wrong change collection")
            ns["coll"] = coll
    for key, kind in (("clusterTime", Kind.LOGICAL_TIME), ("wallTime", Kind.WALL_TIME)):
        if values.get(key) == {"$$exists": True}:
            if fields.get(key) is not kind:
                raise ValueError("event lacks the requested timestamp")
            del values[key]
    implies(values, modeled, "watch.result")


def audit_started(test, calls, coll):
    if "expectEvents" not in test:
        return []
    group, = test["expectEvents"]
    if set(group) != {"client", "events"} or group["client"] != "client0":
        raise ValueError("unrecognized watch observer")
    observed = [e for call in calls for e in call.expect.fields["events"]]
    for entry, event in zip(group["events"], observed, strict=True):
        start = entry["commandStartedEvent"]
        if (set(entry) != {"commandStartedEvent"} or set(start) - {"commandName", "databaseName", "command"}
                or start.get("commandName", event["name"]) != event["name"]
                or start.get("databaseName", DB) != DB or event["database"] != "contract"):
            raise ValueError("unexpected watch event identity")
        expected = deepcopy(start["command"])
        key = "collection" if event["name"] == "getMore" else event["name"]
        if expected[key] != COLL:
            raise ValueError("different watched namespace")
        expected[key] = coll
        actual = event["command"]
        if key == "collection":
            cursor, = calls[0].expect.fields["batches"]
            if (expected.pop("getMore") != {"$$type": ["int", "long"]}
                    or type(cursor["id"]) is not Bind or cursor["id"].kind is not Kind.LIVE_CURSOR
                    or actual.fields["getMore"] != Ref(cursor["id"].name)):
                raise ValueError("unbound watch continuation")
        implies(expected, actual, "watch.started")
    return ["startedFields"]


def audit(plan, offsets, test):
    calls = [plan.steps[i] for i in offsets]
    coll = calls[0].request["collection"]
    checked = ["operationStatus"]
    for op, step in zip(test["operations"], calls, strict=True):
        require_success(step)
        if "expectResult" in op:
            event_fields(op["expectResult"], step.expect.fields["event"], coll)
            checked.append("resultFields")
    status = plan.steps[offsets[0] + 1]
    if (status.request["api"] != "mongoc_change_stream_error_document"
            or status.expect.fields["hasError"] is not False):
        raise ValueError("unchecked watch creation")
    return [*checked, *audit_started(test, calls, coll)]


def extract(root):
    for suite, indices in model.INDEX.items():
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i)
            plan, offsets = model.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit(plan, offsets, data["tests"][i])}
