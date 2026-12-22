"""Audit concrete watch inputs and nested result predicates after compilation."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import watch_catalog, watch_changes as model, watch_programs
from mongo80.terms import Bind, Contains, IfPresent, Kind, Ref
from published_watch_scope import actors
from published_watches import COLL, DB, STREAM, audit_started
from unified import eligible


def inputs(data, suite, index, *, catalog=False):
    test = data["tests"][index]
    gate = eligible(data, test)
    known = {next(iter(e.values()))["id"]: e for e in data["createEntities"]}
    client = {"id": "client0", "useMultipleMongoses": False}
    routed = catalog and suite == model.EXPANDED and index == 8
    if routed:
        if (gate["ordinary"] != ["sharded"]
                or known["shardedDb"] != {"database": {"id": "shardedDb", "client": "client0",
                                                      "databaseName": "shardedDb"}}
                or known["adminDb"] != {"database": {"id": "adminDb", "client": "client0", "databaseName": "admin"}}
                or known["shardedCollection"] != {"collection": {"id": "shardedCollection", "database": "shardedDb",
                                                                 "collectionName": "shardedCollection"}}):
            raise ValueError("unreviewed routed watch profile")
    if suite != model.PATHS:
        client.update(observeEvents=["commandStartedEvent"], ignoreCommandMonitoringEvents=["killCursors"])
    if (gate["gate"] != "candidate" or not routed and "replicaset" not in gate["ordinary"]
            or len(known) != len(data["createEntities"])
            or known["client0"] != {"client": client}
            or known[DB] != {"database": {"id": DB, "client": "client0", "databaseName": DB}}
            or known[COLL] != {"collection": {"id": COLL, "database": DB, "collectionName": COLL}}
            or set(test) - {"description", "operations", "expectEvents", "runOnRequirements"}
            or data["initialData"] != [{"databaseName": DB, "collectionName": COLL, "documents": []}]):
        raise ValueError("unreviewed document watch profile")
    steps = []
    for op in test["operations"]:
        name, owner = op["name"], op["object"]
        keys = {"name", "object", "arguments"}
        if name == "createChangeStream":
            allowed = ("shardedCollection",) if routed else (DB, COLL) if catalog else (COLL,)
            if owner not in allowed or op["saveResultAsEntity"] != STREAM:
                raise ValueError("expected a saved collection stream")
            keys.add("saveResultAsEntity")
        elif name == "iterateUntilDocumentOrError" and owner == STREAM:
            keys = {"name", "object", "expectResult"}
        elif catalog and name in ("dropCollection", "createCollection", "runCommand"):
            database = ("adminDb" if name == "runCommand" else "shardedDb") if routed else DB
            if owner != database:
                raise ValueError("unrecognized database operation")
        elif (name in ("insertOne", "updateOne", "replaceOne", "deleteOne")
              or catalog and name in ("createIndex", "dropIndex", "rename")):
            if owner != COLL and (owner != model.GLOBAL or owner not in actors(data)):
                raise ValueError("unrecognized change writer")
        else:
            raise ValueError("unrecognized document watch operation")
        if set(op) != keys:
            raise ValueError("unknown watch operation field")
        steps.append({"name": name, "actor": owner, "arguments": op.get("arguments", {})})
    return {"suite": suite, "testIndex": index, "steps": steps}


def asserted(expected, actual, path="watch.result", *, root=True):
    if expected == {"$$exists": True} and type(actual) is not IfPresent:
        return
    if expected == {"$$type": "int"} and type(actual) is int and -(2**31) <= actual < 2**31:
        return
    if type(expected) is list:
        if type(actual) is not list:
            raise ValueError(path + " needs an exact array")
        for i, (x, y) in enumerate(zip(expected, actual, strict=True)):
            asserted(x, y, f"{path}[{i}]", root=False)
    elif type(expected) is dict:
        if root and type(actual) is Contains:
            actual = actual.fields
        if type(actual) is not dict or not root and set(actual) - set(expected):
            raise ValueError(path + " must constrain every nested field")
        for key, value in expected.items():
            if value == {"$$unsetOrMatches": {"$$exists": True}} and not root:
                continue  # This admits both absence and every present value.
            if key not in actual or key.startswith("$$"):
                raise ValueError(path + "." + key + " missing or unrecognized")
            asserted(value, actual[key], path + "." + key, root=False)
    else:
        implies(expected, actual, path)


def audit(plan, offsets, test):
    calls = [plan.steps[i] for i in offsets]
    collection = plan.steps[-1].request["collection"]
    generated = None
    checks = ["operationStatus"]
    for op, step in zip(test["operations"], calls, strict=True):
        require_success(step)
        if op["object"] == model.GLOBAL:
            if step.request.get("clientSlot") != 1:
                raise ValueError("wrong writer")
            if op["name"] == "insertOne":
                key = step.expect.fields["events"][0]["command"].fields["documents"][0]["_id"]
                if type(key) is not Bind or key.kind is not Kind.OBJECT_ID:
                    raise ValueError("missing generated key")
                generated = Ref(key.name, key.kind)
        if "expectResult" not in op:
            continue
        event = step.expect.fields["event"]
        expected = deepcopy(op["expectResult"])
        if expected["ns"] != {"db": DB, "coll": COLL}:
            raise ValueError("unrecognized event namespace")
        expected["ns"] = {"db": "contract", "coll": collection}
        if generated and (event.fields["documentKey"] != {"_id": generated}
                          or "fullDocument" in expected and event.fields["fullDocument"]["_id"] != generated):
            raise ValueError("wrong document identity")
        asserted(expected, event)
        checks.append("resultFields")
    return list(dict.fromkeys([*checks, *audit_started(test, [s for s in calls if "clientSlot" not in s.request],
                                                      collection)]))


def audit_catalog(plan, offsets, test):
    calls = [plan.steps[i] for i in offsets]
    collection = calls[next(i for i, op in enumerate(test["operations"])
                            if op["name"] == "createChangeStream")].request.get("collection")
    checks = ["operationStatus"]
    for op, step in zip(test["operations"], calls, strict=True):
        if watch_catalog.CLEAN in step.rules:
            accepted, absent = step.expect.fields["native"].choices
            if (op["name"] != "dropCollection" or accepted != Contains({"success": True}, ("error",))
                    or absent.fields["success"] is not False
                    or absent.fields["error"].fields != {"code": 26, "domain": "server", "message": Kind.NONEMPTY}):
                raise ValueError("only namespace absence may be ignored during cleanup")
        else:
            require_success(step)
        if (op["object"] == model.GLOBAL) != (step.request.get("clientSlot") == 1):
            raise ValueError("catalog writer mismatch")
        if "expectResult" not in op:
            continue
        expected = deepcopy(op["expectResult"])
        if "ns" in expected:
            if expected["ns"] != {"db": DB, "coll": COLL} or not collection:
                raise ValueError("unknown change namespace")
            expected["ns"] = {"db": "contract", "coll": collection}
        for doc in (expected, expected.get("operationDescription", {})):
            if "to" in doc:
                rename, = [o for o in test["operations"] if o["name"] == "rename"]
                if doc["to"] != {"db": DB, "coll": rename["arguments"]["to"]}:
                    raise ValueError("wrong published destination")
                doc["to"] = {"db": "contract", "coll": collection + "_target"}
        asserted(expected, step.expect.fields["event"])
        checks.append("resultFields")
    return list(dict.fromkeys([*checks, *audit_started(test, [s for s in calls if "clientSlot" not in s.request],
                                                      collection)]))


def catalog(root):
    for suite, indices in watch_catalog.INDEX.items():
        name = watch_programs.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i, catalog=True)
            plan, offsets = watch_catalog.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit_catalog(plan, offsets, data["tests"][i])}


def extract(root):
    for suite, indices in model.INDEX.items():
        name = watch_programs.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for i in indices:
            row = inputs(data, suite, i)
            plan, offsets = model.compile_program(row)
            yield row, {"suite": name, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": audit(plan, offsets, data["tests"][i])}
