"""Link each collection-management example to its declared C program."""

import json

from examples import implies
from mongo80 import clustered, collection_management as model, measurements
from mongo80.terms import Kind
from unified import eligible


def remap(value, original, private):
    if value == {"$$type": ["int", "long"]}:
        return Kind.INTEGER
    if type(value) is dict:
        if "documents" in value:
            value = {**value, "documents": measurements.decoded(value["documents"])}
        return {k: remap(v, original, private) for k, v in value.items()}
    if type(value) is list:
        return [remap(v, original, private) for v in value]
    return private if value == original else value


def entities(data):
    client, db, coll = data["createEntities"]
    database = db["database"]["databaseName"]
    name = coll["collection"]["collectionName"]
    if (client != {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"]}}
            or db != {"database": {"id": "database0", "client": "client0", "databaseName": database}}
            or coll != {"collection": {"id": "collection0", "database": "database0", "collectionName": name}}):
        raise ValueError("unknown collection entities")
    return database, name


def images(data, test, change):
    db, name = entities(data)
    create = {"collection": name, model.CAPTURE: {"enabled": not change}}
    ops = [{"name": "dropCollection", "object": "database0", "arguments": {"collection": name}},
           {"name": "createCollection", "object": "database0", "arguments": create},
           {"name": "assertCollectionExists", "object": "testRunner",
            "arguments": {"databaseName": db, "collectionName": name}}]
    if change:
        ops.append({"name": "modifyCollection", "object": "database0", "arguments": {
            "collection": name, model.CAPTURE: {"enabled": True}}})
    if ("initialData" in data or test["operations"] != ops
            or set(test) != {"description", "operations", "expectEvents"}):
        raise ValueError("unreviewed image operations")


def monitor(data, test, plan):
    db, name = entities(data)
    private = plan.steps[0].request["collection"]
    # Omit the explicit empty-collection setup and final catalog read.
    steps = plan.steps[1:1 + len(test["operations"])]
    started = []
    assertions = ["commandEvents", "operationStatus"]
    for op, step in zip(test["operations"], steps, strict=True):
        result = step.expect.fields
        if not result["success"]:
            raise ValueError("published collection operation requires success")
        if op["name"] == "assertCollectionExists":
            if result["exists"] is not True or step.request["collection"] != private:
                raise ValueError("missing collection assertion")
            assertions.append("collectionExists")
            continue
        event, = result["events"]
        started.append(event)
        if "expectResult" in op:
            rows = op["expectResult"]
            if op["name"] == "find":
                rows = measurements.decoded(rows)
            implies(remap(rows, name, private), result["rows"], plan.name)
            assertions.append("rows")
    observer, = test["expectEvents"]
    if observer["client"] != "client0" or set(observer) != {"client", "events"}:
        raise ValueError("unexpected observer")
    for raw, event in zip(observer["events"], started, strict=True):
        command = raw["commandStartedEvent"]
        if (set(raw) != {"commandStartedEvent"} or set(command) - {"command", "databaseName"}
                or command.get("databaseName", db) != db or event["database"] != "contract"):
            raise ValueError("unexpected management event")
        body = remap(command["command"], name, private)
        if next(iter(body)) != event["name"]:
            raise ValueError("wrong event order")
        implies(body, event["command"], plan.name)
    return assertions


def violations(data, test, plan):
    db, name = entities(data)
    seed, create, prepare, reject, fail, read = plan.steps
    index = create.request["models"][0]
    duplicate, = data["initialData"]
    if (duplicate != {"collectionName": name, "databaseName": db, "documents": seed.request["documents"]}
            or set(test) != {"description", "operations", "runOnRequirements"}
            or read.expect.fields["rows"] != duplicate["documents"]):
        raise ValueError("unreviewed preparation data")

    def modification(step):
        body = step.request["command"]
        if body["collMod"] != seed.request["collection"] or step.request["api"] != model.MODIFY:
            raise ValueError("unexpected modification target")
        return {"name": "modifyCollection", "object": "database0",
                "arguments": {"collection": name, "index": body["index"]}}

    setup, ready, insert, final = test["operations"]
    if (not create.expect.fields["success"]
            or setup != {"name": "createIndex", "object": "collection0", "arguments": index}
            or ready != modification(prepare) or not prepare.expect.fields["success"]
            or insert != {"name": "insertOne", "object": "collection0",
                          "arguments": {"document": reject.request["document"]}, "expectError": {"errorCode": 11000}}
            or final != {**modification(fail), "expectError": final["expectError"]}):
        raise ValueError("unreviewed conversion operations")
    for raw, step in ((insert, reject), (final, fail)):
        expected = raw["expectError"]
        observed = step.expect.fields
        if observed["success"] or expected.get("isClientError", False) is not False:
            raise ValueError("expected a server error")
        implies({"domain": "server", "code": expected["errorCode"]}, observed["error"], plan.name)
    error = final["expectError"]
    if set(error) != {"isClientError", "errorCode", "errorResponse"} or "violations" not in error["errorResponse"]:
        raise ValueError("unknown modification error")
    implies(error["errorResponse"], fail.expect.fields["reply"], plan.name)
    return ["serverErrors", "errorResponse", "operationStatus"]


def extract(folder, clustered_rows, series_rows):
    opened, changed, conflict = model.histories()
    programs = {"clustered-indexes": clustered.clients(clustered_rows),
                "timeseries-collection": measurements.clients(series_rows),
                "createCollection-pre_and_post_images": [opened],
                "modifyCollection-pre_and_post_images": [changed],
                "modifyCollection-errorResponse": [conflict]}
    for suite, plans in programs.items():
        data = json.loads((folder / (suite + ".json")).read_text())
        for i, (test, plan) in enumerate(zip(data["tests"], plans, strict=True)):
            profile = "replicaset" if plan.profile == "replica" else "single"
            if profile not in eligible(data, test)["ordinary"]:
                raise ValueError("unknown collection example deployment")
            if plan is conflict:
                assertions = violations(data, test, plan)
            else:
                if plan is opened or plan is changed:
                    images(data, test, plan is changed)
                assertions = monitor(data, test, plan)
            yield {"suite": "collection-management/" + suite, "testIndex": i, "status": "checked",
                   "history": plan.name, "assertions": assertions}
