"""Extract fault inputs and audit published overload assertions separately."""

import json

from examples import require_success
from mongo80 import overload as model
from mongo80.terms import Contains, Long, check
from unified import eligible


def actor(data, op):
    actors = {spec["id"]: (name, spec) for entry in data["createEntities"] for name, spec in entry.items()}
    if len(actors) != len(data["createEntities"]):
        raise ValueError("duplicated actor")
    scope, obj = actors[op["object"]]
    if scope == "collection":
        if obj != {"id": op["object"], "database": obj["database"], "collectionName": "coll"}:
            raise ValueError("unexpected overload namespace")
        kind, obj = actors[obj["database"]]
        if kind != "database":
            raise ValueError("unknown database")
    if scope in ("collection", "database"):
        if obj != {"id": obj["id"], "client": obj["client"], "databaseName": "retryable-writes-tests"}:
            raise ValueError("unexpected overload database")
        kind, obj = actors[obj["client"]]
        if kind != "client":
            raise ValueError("unknown overload client")
    base = {"id": obj["id"], "useMultipleMongoses": False, "ignoreCommandMonitoringEvents": ["killCursors"],
            "observeEvents": ["commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"]}
    if obj not in (base, {**base, "uriOptions": obj.get("uriOptions", {})}):
        raise ValueError("unknown overload observer")
    return scope, obj


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("unexpected overload profile")
    *before, fault, op = test["operations"]
    setup_index = {}
    if before:
        build, = before
        if (op["name"] != "dropIndex" or suite != model.LOOP
                or build != {"name": "createIndex", "object": "retryable-writes-tests",
                             "arguments": build["arguments"]}
                or {"database": {"id": "internal_db", "client": "internal_client",
                                 "databaseName": "retryable-writes-tests"}} not in data["createEntities"]
                or {"collection": {"id": "retryable-writes-tests", "database": "internal_db",
                                   "collectionName": "coll"}} not in data["createEntities"]):
            raise ValueError("unexpected index setup")
        setup_index["setup"] = build["arguments"]
    if suite == model.POOL:
        if ("initialData" in data or data["createEntities"] != [
                {"client": {"id": "client", "useMultipleMongoses": False,
                            "observeEvents": ["connectionCheckedOutEvent", "connectionCheckedInEvent"]}},
                {"client": {"id": "fail_point_client", "useMultipleMongoses": False}},
                {"database": {"id": "database", "client": "client", "databaseName": suite}},
                {"collection": {"id": "collection", "database": "database", "collectionName": "coll"}}]
                or op["object"] != "collection"):
            raise ValueError("unknown connection check-in setup")
        scope, client = "collection", {"id": "client"}
    elif suite == model.MORE:
        if data["createEntities"] != [
                {"client": {"id": "client0", "useMultipleMongoses": False, "observeEvents": [
                    "commandStartedEvent", "commandFailedEvent", "commandSucceededEvent"]}},
                {"client": {"id": "failPointClient", "useMultipleMongoses": False}},
                {"database": {"id": "db", "client": "client0", "databaseName": "default"}},
                {"collection": {"id": "coll", "database": "db", "collectionName": "default"}}]:
            raise ValueError("unknown continuation setup")
        scope, client = "collection", {"id": "client0"}
        if op["object"] != "coll" or ("expectResult" in op and "expectError" in op):
            raise ValueError("unknown continuation call")
    else:
        scope, client = actor(data, op)
    setup = "internal_client" if suite == model.LOOP else "fail_point_client"
    if suite == model.MORE:
        setup = "failPointClient"
    command = fault["arguments"]["failPoint"]
    if ({"client": {"id": setup, "useMultipleMongoses": False}} not in data["createEntities"]
            or fault != {"name": "failPoint", "object": "testRunner",
                         "arguments": {"client": setup, "failPoint": command}}
            or set(op) - {"name", "object", "arguments", "expectError"} - (
                {"expectResult"} if suite == model.MORE else set())
            or set(test) - {"runOnRequirements"} != {"description", "operations", "expectEvents"}
            or test.get("runOnRequirements") != ([{"minServerVersion": "8.0"}]
                                                   if op["name"] == "clientBulkWrite" else None)):
        raise ValueError("unexpected overload setup")
    initial, = data.get("initialData", [{"collectionName": "coll", "databaseName": suite, "documents": []}])
    collection, db = ("default", "default") if suite == model.MORE else ("coll", "retryable-writes-tests")
    if suite == model.POOL:
        db = suite
    if initial != {"collectionName": collection, "databaseName": db,
                   "documents": initial["documents"]}:
        raise ValueError("unknown overload data")
    return {"suite": suite, "testIndex": index, "scope": scope, "client": client["id"],
            "operation": op["name"], "arguments": op.get("arguments", {}), "documents": initial["documents"],
            "options": client.get("uriOptions", {}), "fault": command, **setup_index}


def audit(row, plan, test):
    call, = (s for s in plan.steps if model.RETRY in s.rules)
    result = call.expect.fields
    if (call.request["overloadFaults"] != result["overloadApplied"]
            or row["fault"] != test["operations"][-2]["arguments"]["failPoint"]):
        raise ValueError("unverified overload interruption")
    assertions = ["faultPlacement"]
    if "setup" in row:
        prior = plan.steps[plan.steps.index(call) - 1]
        if prior.command != "createIndexes" or prior.request["models"] != [
                {"keys": row["setup"]["keys"], "options": {"name": row["setup"]["name"]}}]:
            raise ValueError("unverified preparatory index build")
        require_success(prior)
        assertions.append("indexSetup")
    op = test["operations"][-1]
    status = result
    if model.WATCH in call.rules:
        require_success(call)
        accessor = plan.steps[plan.steps.index(call) + 1]
        require_success(accessor)
        if accessor.request["api"] != "mongoc_change_stream_error_document":
            raise ValueError("missing stream error observation")
        status = accessor.expect.fields
        if status["hasError"] != ("expectError" in op):
            raise ValueError("unchecked stream status")
        assertions.append("streamStatus")
    if "expectError" in op:
        if model.bulk.COLLECTION in call.rules:
            if status["server"] != Long(0):
                raise ValueError("expected zero server id")
            failure = status
        elif "hasError" in status:
            failure = status
        else:
            if status["success"] is not False:
                raise ValueError("expected failure, found success")
            failure = status["exception" if model.bulk.CLIENT in call.rules else "error"].fields
        if (op["expectError"] != {"isError": True, "isClientError": False}
                or failure["domain"] != "server" or failure["code"] != row["fault"]["data"]["errorCode"]):
            raise ValueError("unverified overload command error")
        assertions.append("serverError")
    else:
        require_success(call)
        assertions.append("operationSuccess")
        if "expectResult" in op:
            rows = [{"a": d["a"]} for d in result["rows"]]
            check(rows, op["expectResult"], {}, "continued rows")
            assertions.append("continuedRows")
    if row["suite"] == model.POOL:
        pair = [{"connectionCheckedOutEvent": {}}, {"connectionCheckedInEvent": {}}]
        if test["expectEvents"] != [{"client": row["client"], "eventType": "cmap", "events": pair * 3}]:
            raise ValueError("unreviewed pool assertions")
        # Public CMAP evidence has a separate observer history.
        return assertions
    events = []
    for item in result["attemptEvents"]:
        if type(item) is Contains:
            item = item.fields
        phase = item["phase"]
        key = "command" + phase.capitalize() + "Event"
        events.append({key: {"commandName": item["commandName"]}})
    check([{"client": row["client"], "events": events}], test["expectEvents"], {}, "overload notifications")
    return [*assertions, "commandEvents"]


def extract(root):
    for suite in (model.LOOP, model.MAX, model.MORE, model.POOL):
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            op = test["operations"][-1]
            if not (op["object"].startswith("collection") and op["name"] in (*model.READS, *model.WRITES)
                    or op["name"] in (*model.catalog.CASES, *model.catalog.INDEX_WRITES, *model.bulk.NAMES,
                                      "runCommand", "createChangeStream")
                    or suite == model.MORE):
                continue
            row = inputs(data, suite, index)
            plan = model.compile_program(row)
            yield row, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                        "assertions": audit(row, plan, test)}
