"""Extract client inputs and audit independent error assertions from the C driver."""

import json

from mongo80 import concern_errors as model
from mongo80.terms import Long
from unified import eligible


def inputs(data, suite, index):
    test = data["tests"][index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "single" not in gate["ordinary"]:
        raise ValueError("unexpected write concern error gate")
    actors = [{"client": {"id": "client0", "useMultipleMongoses": False}}]
    client = suite == "client-bulkWrite"
    if not client:
        actors += [{"database": {"id": "database0", "client": "client0", "databaseName": model.DATABASE}},
                   {"collection": {"id": "collection0", "database": "database0", "collectionName": "coll"}}]
    initial = [{"collectionName": "coll", "databaseName": model.DATABASE, "documents": []}]
    if data["createEntities"] != actors or data.get("initialData") != (initial if suite == "aggregate" else None):
        raise ValueError("unexpected write concern entities or data")
    setup, op = test["operations"]
    fault = setup["arguments"]["failPoint"]["data"]
    command, = fault["failCommands"]
    expected = {"configureFailPoint": "failCommand", "mode": {"times": 1},
                "data": {"failCommands": [command], "writeConcernError": model.ERROR}}
    if (setup != {"name": "failPoint", "object": "testRunner",
                  "arguments": {"client": "client0", "failPoint": expected}}
            or set(test) != {"description", "operations"}
            or set(op) != {"object", "name", "arguments", "expectError"}
            or op["object"] != ("client0" if client else "collection0")):
        raise ValueError("unrecognized acknowledgement fault")
    return {"suite": suite, "testIndex": index, "operation": op["name"], "arguments": op["arguments"],
            "command": command, "concern": fault["writeConcernError"]}


def audit(plan, assertion):
    call, = (s for s in plan.steps if model.INJECT in s.rules)
    result = call.expect.fields
    if ("beforeConcern" not in result or call.request["injectConcern"] != model.ERROR
            or len(result["events"]) != 1 or result["events"][0]["name"] != call.command):
        raise ValueError("missing acknowledged write")
    if model.BULK in call.rules:
        errors = result["exception"]["writeConcernErrors"]
        if (result["success"] is not False or set(errors) != {"0"}
                or assertion != {"writeConcernErrors": [{"code": errors["0"]["code"]}]}):
            raise ValueError("missing client bulk write concern error")
        return "bulkConcernList"
    if model.BATCH in call.rules:
        if (assertion != {"isError": True} or result["server"] != Long(0) or not result["writeConcern"]
                or result["code"] != model.ERROR["code"]):
            raise ValueError("missing collection bulk write concern error")
        return "bulkFailed"
    issue = result["error"].fields
    if call.request["api"] == "mongoc_collection_insert_many":
        if assertion != {"isError": True} or result["success"] is not False or issue["writeConcern"] is not True:
            raise ValueError("missing multi-insert failure")
        return "insertManyFailed"
    if (result["success"] is not False or issue["writeConcern"] is not True
            or assertion != {"errorCode": issue["code"]}):
        raise ValueError("unverified write concern code")
    return "concernCode"


def extract(root):
    for suite in model.SUITES:
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            vector = inputs(data, suite, index)
            plan = model.compile_program(vector)
            scope = audit(plan, test["operations"][-1]["expectError"])
            yield vector, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                           "assertions": ["injectConcern", scope]}
