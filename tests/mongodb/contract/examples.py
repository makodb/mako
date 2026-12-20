"""Audit a closed subset of libmongoc's published unified CRUD tests offline.

The extractor consumes the pinned source archive only. Keep suite positions
and facts about the checks in the inventory. No payloads become fixtures.
"""

import json

from mongo80.client import Client, example_call
from mongo80.atomic_client import AtomicClient
from mongo80.bulk_client import execute as execute_bulk
from mongo80.stable_client import API_KEYS, api_fields
from mongo80.terms import Bag, Contains, IfPresent, Kind, Long, Number, check

COMMENT = ("insertOne", "insertMany", "deleteOne", "deleteMany", "updateOne",
           "updateMany", "replaceOne", "find", "countDocuments")
SUITES = ("find", "updateOne-sort", "replaceOne-sort", "aggregate", "aggregate-allowdiskuse", "aggregate-let",
          "updateOne-let", "updateMany-let", *(name + "-comment" for name in COMMENT))
BULK = ("ordered", "mixed-namespaces", "results", "partialResults", "update-options", "update-pipeline")
ATOMIC = tuple(f"findOneAnd{method}-{option}" for method in ("Update", "Replace", "Delete")
               for option in ("let", "comment", "hint")) + ("findOneAndUpdate-errorResponse",)


def version(text):
    parts = [int(v) for v in text.split(".")]
    return tuple(parts + [0] * (3 - len(parts)))


def applicable(test):
    [gate] = test.get("runOnRequirements", [{}])
    if set(gate) - {"minServerVersion", "maxServerVersion"}:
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
    if modeled is Kind.DOCUMENT and published == {"$$type": "object"}:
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


def audit(data, test, name):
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
    call = example_call(client, operation["name"], operation["arguments"])
    expected = call.expect.fields
    [group] = test["expectEvents"]
    started = [ev["commandStartedEvent"]["command"] for ev in group["events"]
               if "commandStartedEvent" in ev]
    implies(started, [e["command"] for e in expected["events"]], name + ".command")
    checks = ["startedFields"]
    if "expectResult" in operation:
        value = expected.get("reply", expected.get("rows", expected.get("count")))
        implies(operation["expectResult"], value, name + ".result")
        checks.append("resultFields")
    if "outcome" in test:
        [outcome] = test["outcome"]
        rows = [client.data[k] for k in sorted(client.data)]
        if outcome["documents"] != rows:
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
    call = client.modify(op["name"], op["arguments"])
    expected = call.expect.fields
    checks = []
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
    call, after = execute_bulk(initial, operation["arguments"])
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
        implies(operation["expectResult"], expected["result"], name + ".result")
        checks.append("resultFields")
    if "expectEvents" in test:
        [group] = test["expectEvents"]
        [started] = group["events"]
        [event] = expected["events"]
        implies(started["commandStartedEvent"],
                {"commandName": event["name"], "databaseName": event["database"],
                 "command": event["command"]}, name + ".started")
        checks.append("startedFields")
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


def extract(root):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    for suite in (*SUITES, *ATOMIC):
        data = json.loads((folder / (suite + ".json")).read_text())
        if data.get("runOnRequirements") and (suite not in ATOMIC or not applicable(data)):
            raise ValueError(f"unexpected global guard in {suite}")
        for index, test in enumerate(data["tests"]):
            record = {"suite": suite, "testIndex": index}
            if suite == "aggregate-let" and index == 2:
                yield {**record, "status": "open"}
                continue
            if not applicable(test):
                yield {**record, "status": "other-version"}
            else:
                audit_test = audit_atomic if suite in ATOMIC else audit
                checks = audit_test(data, test, f"{suite}[{index}]")
                yield {**record, "status": "checked", "assertions": checks}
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
            if suffix == "update-options" and index != 3:
                yield {**record, "status": "open"}
                continue
            checks = audit_bulk(data, test, f"{suite}[{index}]")
            yield {**record, "status": "checked", "assertions": checks}
    yield from api_examples(folder.parents[1])
