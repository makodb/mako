"""Translate published change-stream inputs and audit observers afterward."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import watch_failures as failures, watch_programs as model
from mongo80.terms import Bind, Contains, IfPresent, Kind, Labels, Ref
from unified import eligible


DB, COLL, STREAM = "database0", "collection0", "changeStream0"


def inputs(data, suite, index, *, interruption=False):
    test = data["tests"][index]
    gate = eligible(data, test)
    actors = {next(iter(e.values()))["id"]: e for e in data["createEntities"]}
    client = {"id": "client0", "useMultipleMongoses": False}
    if suite in (model.BASE, failures.ERRORS):
        client.update(observeEvents=["commandStartedEvent"], ignoreCommandMonitoringEvents=["killCursors"])
    standalone = interruption and gate["ordinary"] == ["single"]
    if (gate["gate"] != "candidate" or not standalone and "replicaset" not in gate["ordinary"]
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
            if op["object"] != COLL or op.get("saveResultAsEntity") != (None if len(test["operations"]) == 1
                                                                       and interruption else STREAM):
                raise ValueError("unrecognized watch or handle")
            keys.add("arguments")
            if "saveResultAsEntity" in op:
                keys.add("saveResultAsEntity")
        elif name == "insertOne" and op["object"] == COLL:
            keys.add("arguments")
        elif name == "iterateUntilDocumentOrError" and op["object"] == STREAM:
            if "expectResult" in op:
                keys.add("expectResult")
        else:
            raise ValueError("unsupported watch operation")
        if interruption and "expectError" in op:
            keys.add("expectError")
        if set(op) != keys:
            raise ValueError("unknown watch operation field")
        steps.append({"name": name, "arguments": op.get("arguments", {})})
    row = {"suite": suite, "testIndex": index, "steps": steps}
    if interruption:
        row["profile"] = "standalone" if standalone else "replica"
    return row


def exact_children(expected, actual, path, *, root=True):
    """Unified matching allows extra fields at a document root only."""
    if type(expected) is dict:
        if len(expected) == 1 and next(iter(expected)).startswith("$$"):
            return  # The value predicate is checked by the caller.
        if root and type(actual) is Contains:
            actual = actual.fields
        if type(actual) is not dict or not root and set(actual) - set(expected):
            raise ValueError(f"{path} must constrain every nested document field")
        for key, value in expected.items():
            if key not in actual and (value == {"$$exists": False} or
                                      type(value) is dict and set(value) == {"$$unsetOrMatches"}):
                if not root:
                    continue  # The nested dict prohibits the field.
            if key not in actual:
                raise ValueError(f"{path}.{key} must constrain every nested document field")
            exact_children(value, actual[key], path + "." + key, root=False)
    if type(expected) is list:
        for i, (item, pattern) in enumerate(zip(expected, actual, strict=True)):
            exact_children(item, pattern, f"{path}[{i}]", root=False)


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
    exact_children(values, modeled, "watch.result")


def audit_started(test, calls, coll):
    if "expectEvents" not in test:
        return []
    group, = test["expectEvents"]
    if (set(group) - {"client", "events", "ignoreExtraEvents"} or group["client"] != "client0"
            or type(group.get("ignoreExtraEvents", False)) is not bool):
        raise ValueError("unrecognized watch observer")
    observed = [e for call in calls for e in call.expect.fields["events"]
                if not (type(e) is IfPresent and e.pattern["name"] == "killCursors")]
    if group.get("ignoreExtraEvents"):
        observed = observed[:len(group["events"])]
    for entry, event in zip(group["events"], observed, strict=True):
        start = entry["commandStartedEvent"]
        db = "admin" if event["database"] == "admin" else DB
        if (set(entry) != {"commandStartedEvent"} or set(start) - {"commandName", "databaseName", "command"}
                or start.get("commandName", event["name"]) != event["name"]
                or start.get("databaseName", db) != db or event["database"] not in ("admin", "contract")):
            raise ValueError("unexpected watch event identity")
        expected = deepcopy(start["command"])
        key = "collection" if event["name"] == "getMore" else event["name"]
        if key == "aggregate" and type(expected[key]) is int and expected[key] == 1:
            pass
        elif expected[key] != COLL:
            raise ValueError("different watched namespace")
        else:
            expected[key] = coll
        actual = event["command"]
        if key == "collection":
            cursor, = calls[0].expect.fields["batches"]
            if (expected.pop("getMore") not in ({"$$type": ["int", "long"]}, {"$$exists": True})
                    or type(cursor["id"]) is not Bind or cursor["id"].kind is not Kind.LIVE_CURSOR
                    or actual.fields["getMore"] != Ref(cursor["id"].name)):
                raise ValueError("unbound watch continuation")
        if key == "aggregate" and "resumeAfter" in expected["pipeline"][0]["$changeStream"]:
            stage = expected["pipeline"][0]["$changeStream"]
            first = calls[0].expect.fields["batches"][0]["postBatchResumeToken"]
            if (stage["resumeAfter"] != {"$$unsetOrMatches": {"$$exists": True}}
                    or type(first) is not Bind or first.kind is not Kind.TOKEN):
                raise ValueError("unreviewed resume position assertion")
            stage["resumeAfter"] = Ref(first.name)
        implies(expected, actual, "watch.started")
        exact_children(expected, actual, "watch.started")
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


def audit_failure(plan, offsets, test):
    calls = [plan.steps[i] for i in offsets]
    checked = []
    for op, index in zip(test["operations"], offsets, strict=True):
        step = plan.steps[index]
        if "expectError" not in op:
            require_success(step)
            checked.append("operationStatus")
            continue
        expected = op["expectError"]
        status = plan.steps[index + 1]
        fields = status.expect.fields
        reply = fields["reply"].fields
        if (op["name"] not in ("createChangeStream", "iterateUntilDocumentOrError")
                or step.expect.fields["success"] is not (op["name"] == "createChangeStream")
                or set(expected) - {"errorCode", "errorCodeName", "errorLabelsContain"}
                or status.request["api"] != "mongoc_change_stream_error_document"
                or fields["hasError"] is not True or fields["domain"] != "server"
                or fields["code"] != expected["errorCode"] or reply["code"].value != expected["errorCode"]):
            raise ValueError("watch status or error code mismatch")
        if "errorCodeName" in expected and reply["codeName"] != expected["errorCodeName"]:
            raise ValueError("watch error name mismatch")
        if "errorLabelsContain" in expected:
            labels = reply["errorLabels"]
            if type(labels) is not Labels or not set(expected["errorLabelsContain"]) <= set(labels.required):
                raise ValueError("watch label mismatch")
        checked.append("serverError")
    return list(dict.fromkeys([*checked, *audit_started(test, calls, calls[0].request["collection"])]))


def errors(root):
    for suite, indices in failures.INDEX.items():
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i, interruption=True)
            plan, offsets = failures.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit_failure(plan, offsets, data["tests"][i])}
