"""Watch entities select which client, database and collection own each operation."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import watch_programs, watch_resume, watch_scope as model
from mongo80.terms import Bind, Kind, Ref
from published_watches import COLL, DB, STREAM, audit_failure, audit_started, exact_children
from unified import eligible


def actors(data):
    known = {next(iter(e.values()))["id"]: e for e in data["createEntities"]}
    if len(known) != len(data["createEntities"]):
        raise ValueError("duplicate watch actor")
    owners = {"client0": {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"],
                                      "ignoreCommandMonitoringEvents": ["killCursors"],
                                      "useMultipleMongoses": False}},
              "globalClient": {"client": {"id": "globalClient", "useMultipleMongoses": False}},
              DB: {"database": {"id": DB, "client": "client0", "databaseName": DB}},
              COLL: {"collection": {"id": COLL, "database": DB, "collectionName": COLL}}}
    for name, (db, coll) in model.GLOBAL.items():
        if name not in known:
            continue
        parent = "globalDatabase" + str(db)
        owners[parent] = {"database": {"id": parent, "client": "globalClient", "databaseName": "database" + str(db)}}
        owners[name] = {"collection": {"id": name, "database": parent, "collectionName": "collection" + str(coll)}}
    if any(known.get(key) != value for key, value in owners.items()):
        raise ValueError("watch reader and writer bindings")
    return owners


def inputs(data, suite, index, *, interrupt=False):
    test = data["tests"][index]
    gate = eligible(data, test)
    if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
            or set(test) - {"description", "operations", "expectEvents", "runOnRequirements"}
            or data.get("initialData") != (None if suite in (watch_resume.ALLOW, watch_resume.LABELS) else
                                            [{"databaseName": DB, "collectionName": COLL, "documents": []}])):
        raise ValueError("unreviewed watch with external writer")
    known = actors(data)
    steps = []
    operations = list(test["operations"])
    if interrupt:
        failure = operations.pop(0)
        fault = failure["arguments"]["failPoint"]
        if failure != {"name": "failPoint", "object": "testRunner",
                       "arguments": {"client": "globalClient", "failPoint": fault}}:
            raise ValueError("expected one declared watch fault before opening")
    for op in operations:
        name, actor = op["name"], op["object"]
        if name == "createChangeStream":
            if (set(op) != {"object", "name", "arguments", "saveResultAsEntity"}
                    or op["saveResultAsEntity"] != STREAM or actor not in model.SCOPES):
                raise ValueError("unreviewed watch entity")
        elif name == "insertOne":
            if actor not in known or actor not in model.GLOBAL or set(op) != {"object", "name", "arguments"}:
                raise ValueError("unrecognized writer entity")
        elif (name != "iterateUntilDocumentOrError" or actor != STREAM
              or set(op) not in ({"object", "name", "expectResult"}, {"object", "name", "expectError"})):
            raise ValueError("unreviewed watch iteration")
        steps.append({"name": name, "actor": actor, "arguments": op.get("arguments", {})})
    row = {"suite": suite, "testIndex": index, "steps": steps}
    if interrupt:
        row["fault"] = fault
    return row


def check_event(expected, result, collection, ids):
    published = deepcopy(expected)
    actual = result.fields
    ns = published["ns"]
    if ns["db"] not in ("database0", "database1") or ns["coll"] not in ("collection0", "collection1"):
        raise ValueError("unexpected source namespace")
    ns["db"] = "contract" + ("_other" if ns["db"] == "database1" else "")
    ns["coll"] = collection + ("_other" if ns["coll"] == "collection1" else "")
    for key in ("_id", "documentKey"):
        if key in published and (published.pop(key) != {"$$exists": True} or key not in actual):
            raise ValueError("missing change field")
    full = published["fullDocument"]
    ident = actual["fullDocument"]["_id"]
    if (full.get("_id") != {"$$exists": True} or type(ident) is not Ref or ident.name not in ids
            or actual["documentKey"] != {"_id": ident} or actual["_id"] is not Kind.TOKEN):
        raise ValueError("missing generated identity")
    del full["_id"]
    observed = {**actual, "fullDocument": {k: v for k, v in actual["fullDocument"].items() if k != "_id"}}
    implies(published, observed, "watch.scope")
    exact_children(published, observed, "watch.scope")


def audit(plan, offsets, test):
    if any("expectError" in op for op in test["operations"]):
        return audit_failure(plan, offsets, test)
    calls = [plan.steps[i] for i in offsets]
    collection = plan.steps[-1].request["collection"].removesuffix("_other")
    ids = set()
    for op, step in zip(test["operations"], calls, strict=True):
        require_success(step)
        if op["name"] == "insertOne":
            value = step.expect.fields["events"][0]["command"].fields["documents"][0]["_id"]
            if step.request.get("clientSlot") != 1 or type(value) is not Bind or value.kind is not Kind.OBJECT_ID:
                raise ValueError("writer requires a fresh ID")
            ids.add(value.name)
        if "expectResult" in op:
            check_event(op["expectResult"], step.expect.fields["event"], collection, ids)
    monitored = [s for s in calls if "clientSlot" not in s.request]
    return ["operationStatus", "resultFields", *audit_started(test, monitored, collection)]


def extract(root):
    for suite, indices in model.INDEX.items():
        name = watch_programs.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i)
            plan, offsets = model.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit(plan, offsets, data["tests"][i])}


def resumes(root):
    for suite, indices in watch_resume.INDEX.items():
        name = watch_programs.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i, interrupt=True)
            plan, offsets = watch_resume.compile_program(row)
            test = data["tests"][i]
            body = {**test, "operations": test["operations"][1:]}
            if suite == watch_programs.BASE:
                actions = watch_resume.series_actions(row["fault"])
                if (plan.steps[offsets[4]].request["watchFault"] != actions
                        or plan.steps[offsets[-1]].expect.fields["watchApplied"] != actions
                        or not all(plan.steps[j].request["watchSeries"] for j in offsets[4:])):
                    raise ValueError("watch series fault placement")
            elif (plan.steps[offsets[2]].command != "getMore"
                  or plan.steps[offsets[2]].request["watchFault"] != watch_resume.action(row["fault"])
                  or plan.steps[offsets[2]].expect.fields["watchApplied"] != [watch_resume.action(row["fault"])]):
                raise ValueError("watch fault placement")
            checked = audit(plan, offsets, body)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": [*checked, "getMoreFault"]}
