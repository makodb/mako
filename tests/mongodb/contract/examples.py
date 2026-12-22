"""Audit a closed subset of libmongoc's published unified tests offline.

The extractor consumes the pinned source archive only. Keep suite positions
and facts about the checks in the inventory. No payloads become fixtures.
"""

import json

from mongo80.client import Client, example_call
from mongo80.atomic_client import AtomicClient
from mongo80.bulk_client import execute as execute_bulk
from mongo80.output_client import execute as execute_output
from mongo80.stable_client import API_KEYS, api_fields
from mongo80.stream_image_client import image_plan, histories as image_histories
from mongo80.terms import Bag, Contains, IfPresent, Kind, Long, Number, Ref, check

COMMENT = ("insertOne", "insertMany", "deleteOne", "deleteMany", "updateOne",
           "updateMany", "replaceOne", "find", "countDocuments")
WRITE_HINTS = tuple(name + "-hint" for name in
                    ("updateOne", "updateMany", "replaceOne", "deleteOne", "deleteMany"))
SUITES = ("find", "find-let", "find-allowdiskuse", "updateOne-sort", "replaceOne-sort",
          "aggregate", "aggregate-allowdiskuse", "aggregate-let",
          "updateOne-let", "updateMany-let", "replaceOne-let", "deleteOne-let", "deleteMany-let",
          *WRITE_HINTS,
          *(name + "-comment" for name in COMMENT))
BULK = ("ordered", "mixed-namespaces", "results", "partialResults", "update-options", "update-pipeline",
        "delete-options", "replaceOne-sort", "updateOne-sort", "options")
ATOMIC = tuple(f"findOneAnd{method}-{option}" for method in ("Update", "Replace", "Delete")
               for option in ("let", "comment", "hint")) + ("findOneAndUpdate-errorResponse",)


def version(text):
    parts = [int(v) for v in text.split(".")]
    return tuple(parts + [0] * (3 - len(parts)))


def applicable(test):
    [gate] = test.get("runOnRequirements", [{}])
    if (gate.get("serverless", "forbid") != "forbid"
            or set(gate) - {"minServerVersion", "maxServerVersion", "serverless"}):
        raise ValueError("unmodeled driver version guard")
    return (version(gate.get("minServerVersion", "0")) <= (8, 0, 0)
            <= version(gate.get("maxServerVersion", "999")))


def implies(published, modeled, path):
    """Only check explicitly constrained subfields of these published examples."""
    open_fields = modeled.absent if type(modeled) is Contains else None
    if type(modeled) is Contains:
        modeled = modeled.fields
    if type(modeled) is Number:
        modeled = modeled.value
    if type(modeled) is Bag:
        check(modeled, published, {}, path)
        return
    if modeled is Kind.LIVE_CURSOR and published == {"$$type": ["int", "long"]}:
        return
    if modeled is Kind.UNIT_DOUBLE and published == {"$$type": "double"}:
        return
    if (modeled is Kind.DOCUMENT or type(modeled) is dict) and published == {"$$type": "object"}:
        return
    if type(modeled) in (str, dict) and published == {"$$type": ["string", "object"]}:
        return
    if type(published) is dict and type(modeled) is dict:
        for key, value in published.items():
            if value == {"$$exists": False}:
                if key in modeled or open_fields is not None and key not in open_fields:
                    raise ValueError(f"{path}.{key} must be absent")
                continue
            if type(value) is dict and "$$unsetOrMatches" in value:
                if key not in modeled:
                    if open_fields is not None and key not in open_fields:
                        raise ValueError(f"{path}.{key} lacks an optional constraint")
                    continue
                value = value["$$unsetOrMatches"]
                if type(modeled[key]) is IfPresent:
                    implies(value, modeled[key].pattern, path + "." + key)
                    continue
            if key not in modeled:
                raise ValueError(f"{path}.{key} absent from modeled obligations")
            implies(value, modeled[key], path + "." + key)
        return
    if type(published) is list and type(modeled) is list and len(published) == len(modeled):
        for i, (left, right) in enumerate(zip(published, modeled)):
            implies(left, right, f"{path}[{i}]")
        return
    if type(modeled) is Long:
        modeled = int(modeled)
    if type(published) is not type(modeled) or published != modeled:
        raise ValueError(f"{path} disagrees with published driver assertion")


def asserted(expected, actual, path="result", *, root=True):
    if expected == {"$$exists": True} and type(actual) is not IfPresent:
        return
    if expected == {"$$type": "int"} and type(actual) is int and -(2**31) <= actual < 2**31:
        return
    if expected == {"$$type": "array"} and type(actual) is list:
        return
    if type(expected) is list:
        if type(actual) is not list:
            raise ValueError(path + " needs an exact array")
        for i, (x, y) in enumerate(zip(expected, actual, strict=True)):
            asserted(x, y, f"{path}[{i}]", root=False)
    elif type(expected) is dict:
        absent = None
        if root and type(actual) is Contains:
            absent = actual.absent
            actual = actual.fields
        if type(actual) is not dict or not root and set(actual) - set(expected):
            raise ValueError(path + " must constrain every nested field")
        for key, value in expected.items():
            if (type(value) is dict and set(value) == {"$$exists"} and value["$$exists"] is False):
                if key in actual or absent is not None and key not in absent:
                    raise ValueError(path + "." + key + " must be absent")
                continue
            if value == {"$$unsetOrMatches": {"$$exists": True}} and not root:
                continue  # This admits both absence and every present value.
            if key not in actual or key.startswith("$$"):
                raise ValueError(path + "." + key + " missing or unrecognized")
            if (type(value) is dict and set(value) == {"$$unsetOrMatches"}
                    and value["$$unsetOrMatches"] is False and type(actual[key]) is IfPresent):
                if actual[key].pattern is not False:
                    raise ValueError(path + "." + key + " must be absent or false")
                continue
            asserted(value, actual[key], path + "." + key, root=False)
    else:
        implies(expected, actual, path)


def require_success(call):
    """Most helpers return a boolean. A collection bulk returns a server ID."""
    fields = call.expect.fields
    if "client.collection_groups" in call.rules:
        selected = fields.get("server")
        if (type(selected) is Ref and selected.kind is Kind.POSITIVE
                and "error" in call.expect.absent and fields["reply"].fields.get("writeErrors") == []
                and "writeConcernErrors" in fields["reply"].absent):
            return
    elif fields.get("success") is True:
        return
    raise ValueError(f"{call.command} lacks an operation success predicate")


def audit_output(data, test, name):
    [initial, *other] = data["initialData"]
    [operation] = test["operations"]
    [entity] = [e["collection"] for e in data["createEntities"]
                if e.get("collection", {}).get("id") == operation["object"]]
    if (entity["collectionName"] != initial["collectionName"] or operation["name"] != "aggregate"
            or test.get("runOnRequirements") and not applicable(test)):
        raise ValueError(f"unreviewed output operation in {name}")
    args = operation["arguments"]
    end = args["pipeline"][-1]
    target = end["$out"] if "$out" in end else end["$merge"]["into"]
    if other and (len(other) != 1 or other[0]["databaseName"] != initial["databaseName"]
                  or other[0]["collectionName"] != target or other[0]["documents"]):
        raise ValueError(f"unreviewed output collection in {name}")
    client, dest = Client("input"), Client("output")
    client.collection, dest.collection = initial["collectionName"], target
    client.insert(initial["documents"], many=True)
    dest.catalog.exists = bool(other)
    options = entity.get("collectionOptions", {})
    if set(options) - {"readConcern"}:
        raise ValueError(f"unreviewed collection options in {name}")
    inherited = options.get("readConcern", {}).get("level")
    call = execute_output(client, dest, args["pipeline"], inherited=inherited,
                          **{k: v for k, v in args.items() if k != "pipeline"})
    [group] = test["expectEvents"]
    [started] = group["events"]
    [event] = call.expect.fields["events"]
    implies(started["commandStartedEvent"]["command"], event["command"], name + ".started")
    if "expectError" in operation:
        if operation["expectError"] != {"isError": True} or call.expect.fields["success"] or "outcome" in test:
            raise ValueError(f"unexpected output error in {name}")
        return ["startedFields", "isError"]
    if not call.expect.fields["success"] or "expectResult" in operation:
        raise ValueError(f"unexpected output result in {name}")
    [outcome] = test["outcome"]
    if outcome["collectionName"] != dest.collection or outcome["databaseName"] != initial["databaseName"]:
        raise ValueError(f"incorrect output namespace in {name}")
    check(outcome["documents"], [dest.data[k] for k in sorted(dest.data)], {}, name + ".finalDocuments")
    return ["startedFields", "finalDocuments", "operationStatus"]


def audit(data, test, name):
    if name.startswith("aggregate-let[") and "$out" in test["operations"][0]["arguments"]["pipeline"][-1]:
        return audit_output(data, test, name)
    if name.startswith("find-allowdiskuse[") and "initialData" not in data:
        # Command monitoring only. There is no assertion about result rows.
        [entity] = [e["collection"] for e in data["createEntities"] if "collection" in e]
        initial, other = {**entity, "documents": []}, []
        if "expectResult" in test["operations"][0] or "outcome" in test:
            raise ValueError("data-dependent example requires initial data")
    else:
        initial, *other = data["initialData"]
    if other and (not name.startswith("aggregate-let[") or any(e["documents"] for e in other)):
        raise ValueError("unexpected multi-collection setup")
    [operation] = test["operations"]
    if "expectError" in operation:
        raise ValueError("unsupported error example")
    client = Client("audit")
    client.collection = initial["collectionName"]
    if initial["documents"]:
        client.insert(initial["documents"], many=True)
    args = operation["arguments"]
    call = example_call(client, operation["name"], args)
    require_success(call)
    expected = call.expect.fields
    [group] = test["expectEvents"]
    started = [ev["commandStartedEvent"] for ev in group["events"]
               if "commandStartedEvent" in ev]
    for want, event in zip(started, expected["events"], strict=True):
        if "databaseName" in want and event["database"] != "contract":
            raise ValueError(f"{name} unexpected CRUD database")
        implies(want, {"commandName": event["name"], "command": event["command"],
                       "databaseName": initial.get("databaseName")}, name + ".command")
    checks = ["startedFields"]
    if "expectResult" in operation:
        value = expected.get("reply", expected.get("rows", expected.get("count")))
        implies(operation["expectResult"], value, name + ".result")
        checks.append("resultFields")
    else:
        checks.append("operationStatus")
    if "outcome" in test:
        [outcome] = test["outcome"]
        rows = [client.data[k] for k in sorted(client.data)]
        if (outcome["collectionName"] != client.collection
                or outcome["databaseName"] != initial["databaseName"] or outcome["documents"] != rows):
            raise ValueError(f"{name} final document state disagrees with driver definition")
        checks.append("finalDocuments")
    return checks


def audit_atomic(data, test, name):
    [initial] = data["initialData"]
    client = AtomicClient("audit")
    client.collection = initial["collectionName"]
    client.insert(initial["documents"], many=True)
    *setup, op = test["operations"]
    for before in setup:
        args = before["arguments"]
        if before["name"] == "createIndex":
            client.setup({"createIndexes": client.collection, "indexes": [
                {"key": args["keys"], "name": "x_1", "unique": args["unique"]}]})
        elif before["name"] == "modifyCollection" and args["collection"] == client.collection:
            client.setup({"collMod": client.collection, "validator": args["validator"]})
        else:
            raise ValueError(f"{name} unexpected setup")
        require_success(client.calls[-1])
    call = client.modify(op["name"], op["arguments"])
    expected = call.expect.fields
    checks = ["operationStatus"] if setup else []
    if "expectError" in op:
        error = op["expectError"]
        if expected["success"] or set(error) != {"errorCode", "errorResponse"}:
            raise ValueError(f"{name} unmodeled error")
        implies(error["errorCode"], expected["error"].fields["code"], name + ".error")
        implies(error["errorResponse"], expected["reply"], name + ".errorResponse")
        checks.extend(("errorCode", "errorResponse"))
    elif not expected["success"]:
        raise ValueError(f"{name} unexpected error")
    if "expectResult" in op:
        implies(op["expectResult"], expected["reply"].fields["value"], name + ".result")
        checks.append("resultFields")
    elif "expectError" not in op:
        require_success(call)
        checks.append("operationStatus")
    if "expectEvents" in test:
        [group] = test["expectEvents"]
        [started] = group["events"]
        [event] = expected["events"]
        implies(started["commandStartedEvent"]["command"], event["command"], name + ".started")
        checks.append("startedFields")
    if "outcome" in test:
        [entry] = test["outcome"]
        check(entry["documents"], [client.data[k] for k in sorted(client.data)], {}, name + ".outcome")
        checks.append("finalDocuments")
    return checks


def namespace(entry):
    return entry["databaseName"] + "." + entry["collectionName"]


def audit_bulk(data, test, name):
    [operation] = test["operations"]
    if operation["name"] != "clientBulkWrite" or test.get("runOnRequirements"):
        raise ValueError(f"unreviewed operation or guard in {name}")
    initial = {namespace(entry): {row["_id"]: row for row in entry["documents"]}
               for entry in data["initialData"]}
    [client] = [e["client"] for e in data["createEntities"]
                if e.get("client", {}).get("id") == operation["object"]]
    call, after = execute_bulk(initial, operation["arguments"], client.get("uriOptions"))
    expected = call.expect.fields
    checks = []
    if "expectError" in operation:
        if expected["success"] or "exception" not in expected:
            raise ValueError(f"{name} missing bulk exception")
        published = operation["expectError"]["expectResult"]
        if "$$unsetOrMatches" in published:
            if "result" not in call.expect.absent:
                raise ValueError(f"{name} expected no partial result")
        else:
            implies(published, expected["result"], name + ".partialResult")
        checks.append("partialResult")
    else:
        if not expected["success"]:
            raise ValueError(f"{name} unexpected bulk exception")
        if "expectResult" in operation:
            implies(operation["expectResult"], expected["result"], name + ".result")
            checks.append("resultFields")
        elif "outcome" not in test or "expectEvents" not in test:
            raise ValueError(f"{name} requires an explicit observation")
        else:
            checks.append("operationStatus")
    if "expectEvents" in test:
        [group] = test["expectEvents"]
        started, *tail = group["events"]
        [event] = expected["events"]
        implies(started["commandStartedEvent"],
                {"commandName": event["name"], "databaseName": event["database"],
                 "command": event["command"]}, name + ".started")
        checks.append("startedFields")
        if tail:
            [success] = tail
            if not expected["success"]:
                raise ValueError(f"{name} unreviewed error reply")
            result = expected["result"]
            summary = {"ok": 1, "nErrors": 0, "nMatched": result["matchedCount"],
                       "nModified": result["modifiedCount"]}
            implies(success["commandSucceededEvent"], {"commandName": event["name"], "reply": summary},
                    name + ".succeeded")
            checks.append("replyFields")
    if "outcome" in test:
        for entry in test["outcome"]:
            collection = after[namespace(entry)]
            rows = [collection[key] for key in sorted(collection)]
            check(entry["documents"], rows, {}, name + ".finalDocuments")
        checks.append("finalDocuments")
    return checks


def api_examples(folder):
    """Audit only the API fields on every event in the two versioned CRUD suites."""
    for suffix in ("", "-strict"):
        suite = "versioned_api/crud-api-version-1" + suffix
        data = json.loads((folder / (suite + ".json")).read_text())
        clients = {e["client"]["id"]: api_fields(e["client"]["serverApi"])
                   for e in data["createEntities"] if "client" in e}
        if not applicable(data):
            raise ValueError(f"version guards changed in {suite}")
        for index, test in enumerate(data["tests"]):
            eligible = False
            for guard in test.get("runOnRequirements", [{}]):
                if guard.get("serverless", "forbid") != "forbid":
                    raise ValueError("unreviewed serverless profile")
                versions = {k: v for k, v in guard.items() if k != "serverless"}
                eligible |= applicable({"runOnRequirements": [versions]})
            if not eligible:
                raise ValueError(f"unexpected version in {suite}")
            events = 0
            for group in test["expectEvents"]:
                for ev in group["events"]:
                    command = ev["commandStartedEvent"]["command"]
                    settings = {key: command[key] for key in API_KEYS}
                    implies(settings, clients[group["client"]], suite + ".api")
                    events += 1
            if not events:
                raise ValueError("missing API observations")
            yield {"suite": suite, "testIndex": index, "status": "checked",
                   "assertions": ["apiFields"], "events": events}


def audit_image(initial, test, name):
    setup, watch, update, read = test["operations"]
    operations = [(op["name"], op["object"]) for op in test["operations"]]
    if (operations != [("runCommand", "database0"), ("createChangeStream", "collection0"),
                       ("updateOne", "collection0"), ("iterateUntilDocumentOrError", "changeStream0")]
            or watch["saveResultAsEntity"] != "changeStream0" or test.get("runOnRequirements")):
        raise ValueError(f"{name} unexpected stream schedule")
    args = dict(watch["arguments"])
    if args.pop("pipeline") != []:
        raise ValueError(f"{name} unexpected stream filter")
    [(field, mode)] = args.items()
    cmd = setup["arguments"]["command"]
    setting = cmd["changeStreamPreAndPostImages"]
    plan = image_plan(field, mode, setting["enabled"])
    by_name = {s.command: s for s in plan.steps if s.command}
    initial_collection = initial["collectionName"]
    collection = by_name["aggregate"].request["collection"]
    implies(initial["documents"], [by_name["insert"].request["document"]], name + ".initial")
    if (cmd["collMod"] != initial_collection or setup["arguments"]["commandName"] != "collMod"
            or set(cmd) != {"collMod", "changeStreamPreAndPostImages"}):
        raise ValueError(f"{name} unexpected image configuration")
    implies({**cmd, "collMod": collection}, by_name["collMod"].request["command"], name + ".setup")
    implies(update["arguments"], by_name["update"].request, name + ".update")
    for step in ("collMod", "aggregate", "update"):
        require_success(by_name[step])
    [group] = test["expectEvents"]
    [started] = group["events"]
    if (set(group) != {"client", "events"} or group["client"] != "client0"
            or set(started) != {"commandStartedEvent"} or set(started["commandStartedEvent"]) != {"command"}):
        raise ValueError(f"{name} unexpected image observer")
    aggregate = started["commandStartedEvent"]["command"]
    if aggregate["aggregate"] != initial_collection:
        raise ValueError(f"{name} unexpected image watch collection")
    # The final find is an external postcondition, outside this observer.
    ignored = {"collMod", "insert", "update", "getMore", "killCursors"}
    if plan.steps[-1].command != "find":
        raise ValueError(f"{name} missing image postcondition")
    [event] = [event for step in plan.steps[:-1] for event in step.expect.fields["events"]
               if event["name"] not in ignored]
    if event["name"] != "aggregate":
        raise ValueError(f"{name} unexpected monitored command")
    implies({**aggregate, "aggregate": collection}, event["command"], name + ".started")
    result = by_name["getMore"].expect.fields
    if "expectError" in read:
        [status] = [s for s in plan.steps if "client.image_status" in s.rules]
        error = status.expect.fields
        if (read["expectError"] != {"isClientError": False} or result["success"]
                or not error["hasError"] or error["reply"].fields["ok"].value != 0):
            raise ValueError(f"{name} expected stream server error")
        return plan.name, "serverError"
    expected = read["expectResult"]
    if not result["success"] or expected["ns"] != {"db": initial["databaseName"], "coll": initial_collection}:
        raise ValueError(f"{name} expected a change on the configured namespace")
    implies({**expected, "ns": {"db": "contract", "coll": collection}}, result["event"], name + ".change")
    return plan.name, "resultFields"


def image_examples(folder):
    suite = "change_streams/unified/change-streams-pre_and_post_images"
    data = json.loads((folder / (suite + ".json")).read_text())
    [guard] = data["runOnRequirements"]
    if ("replicaset" not in guard["topologies"] or guard["serverless"] != "forbid"
            or set(guard) != {"topologies", "serverless", "minServerVersion"}
            or version(guard["minServerVersion"]) > (8, 0, 0)):
        raise ValueError("unreviewed image profile")
    [initial] = data["initialData"]
    if data["createEntities"] != [
            {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"],
                        "ignoreCommandMonitoringEvents": ["collMod", "insert", "update", "getMore", "killCursors"]}},
            {"database": {"id": "database0", "client": "client0", "databaseName": initial["databaseName"]}},
            {"collection": {"id": "collection0", "database": "database0", "collectionName": initial["collectionName"]}}]:
        raise ValueError("unreviewed image observer configuration")
    remaining = {p.name for p in image_histories()}
    for index, test in enumerate(data["tests"]):
        plan, check = audit_image(initial, test, f"{suite}[{index}]")
        remaining.remove(plan)
        yield {"suite": suite, "testIndex": index, "history": plan, "status": "checked",
               "assertions": ["operationStatus", "startedFields", check]}
    if remaining:
        raise ValueError(f"unmatched image scenarios {remaining}")


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in (*SUITES, *ATOMIC):
        data = json.loads((folder / (suite + ".json")).read_text())
        guarded = (*ATOMIC, *WRITE_HINTS, "find-allowdiskuse")
        if data.get("runOnRequirements") and (suite not in guarded or not applicable(data)):
            raise ValueError(f"unexpected global guard in {suite}")
        for index, test in enumerate(data["tests"]):
            record = {"suite": suite, "testIndex": index}
            if not applicable(test):
                yield {**record, "status": "other-version"}
            else:
                audit_test = audit_atomic if suite in ATOMIC else audit
                checks = audit_test(data, test, f"{suite}[{index}]")
                yield {**record, "status": "checked", "assertions": checks}
    for suite in ("aggregate-merge", "aggregate-out-readConcern"):
        data = json.loads((folder / (suite + ".json")).read_text())
        [guard] = data["runOnRequirements"]
        if (set(guard) - {"topologies", "serverless", "minServerVersion"}
                or "replicaset" not in guard.get("topologies", ["replicaset"])
                or guard.get("serverless", "forbid") != "forbid"
                or version(guard["minServerVersion"]) > (8, 0, 0)):
            raise ValueError(f"unreviewed writing pipeline profile in {suite}")
        for index, test in enumerate(data["tests"]):
            checks = audit_output(data, test, f"{suite}[{index}]")
            yield {"suite": suite, "testIndex": index, "status": "checked", "assertions": checks}
    for suffix in BULK:
        suite = "client-bulkWrite-" + suffix
        data = json.loads((folder / (suite + ".json")).read_text())
        [guard] = data["runOnRequirements"]
        if guard.get("serverless", "forbid") != "forbid":
            raise ValueError(f"unsupported serverless requirements in {suite}")
        version_guard = {k: v for k, v in guard.items() if k != "serverless"}
        if not applicable({"runOnRequirements": [version_guard]}):
            raise ValueError(f"outside the 8.0 profile in {suite}")
        for index, test in enumerate(data["tests"]):
            record = {"suite": suite, "testIndex": index}
            checks = audit_bulk(data, test, f"{suite}[{index}]")
            yield {**record, "status": "checked", "assertions": checks}
    yield from api_examples(folder.parents[1])
    yield from image_examples(folder.parents[1])
