"""Extract client inputs and audit independent error assertions from the C driver."""

import json

from examples import require_success
from mongo80 import concern_catalog as catalog
from mongo80 import concern_errors as model
from mongo80 import concern_files as files
from mongo80.terms import Long
from published_grid_ids import decode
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
    expect_initial = initial if suite in ("aggregate", catalog.COLLECTIONS) else None
    if data["createEntities"] != actors or data.get("initialData") != expect_initial:
        raise ValueError("unexpected write concern entities or data")
    *prior, setup, op = test["operations"]
    owner = "client0" if client else "collection0"
    if suite == catalog.COLLECTIONS:
        owner = {"dropDatabase": "client0", "rename": "collection0"}.get(op["name"], "database0")
    if not prior and op["name"] in ("createCollection", "rename", "dropIndex", "dropIndexes"):
        raise ValueError("missing catalog setup")
    if prior:
        if op["name"] in ("createCollection", "rename"):
            argument = "collection" if op["name"] == "createCollection" else "to"
            start = {"object": "database0", "name": "dropCollection",
                     "arguments": {"collection": op["arguments"][argument]}}
        elif op["name"] in ("dropIndex", "dropIndexes"):
            start = {"object": "collection0", "name": "createIndex",
                     "arguments": {"keys": {"x": 1}, "name": "x_1"}}
        else:
            raise ValueError("unexpected catalog setup")
        if prior != [start]:
            raise ValueError("unknown catalog precondition")
    fault = setup["arguments"]["failPoint"]["data"]
    command, = fault["failCommands"]
    expected = {"configureFailPoint": "failCommand", "mode": {"times": 1},
                "data": {"failCommands": [command], "writeConcernError": model.ERROR}}
    if (setup != {"name": "failPoint", "object": "testRunner",
                  "arguments": {"client": "client0", "failPoint": expected}}
            or set(test) != {"description", "operations"}
            or set(op) != {"object", "name", "expectError"} | (set() if op["name"] == "dropIndexes" else {"arguments"})
            or op["object"] != owner):
        raise ValueError("unrecognized acknowledgement fault")
    return {"suite": suite, "testIndex": index, "operation": op["name"], "arguments": op.get("arguments", {}),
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


def extract(root, suites=model.SUITES, compile_program=model.compile_program):
    for suite in suites:
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        for index, test in enumerate(data["tests"]):
            vector = inputs(data, suite, index)
            plan = compile_program(vector)
            scope = audit(plan, test["operations"][-1]["expectError"])
            assertions = ["injectConcern", scope]
            if len(test["operations"]) == 3:
                command = {"dropCollection": "drop", "createIndex": "createIndexes"}[test["operations"][0]["name"]]
                setup, = (s for s in plan.steps if catalog.SETUP in s.rules and s.command == command)
                require_success(setup)
                assertions.append("catalogSetup")
            if vector["operation"] == "dropIndexes":
                selected, = (s for s in plan.steps if catalog.WILDCARD in s.rules)
                if selected.request["index"] != "*":
                    raise ValueError("expected a wildcard index selector")
                assertions.append("wildcardConcern")
            yield vector, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                           "assertions": assertions}


def catalog_examples(root):
    return extract(root, (catalog.COLLECTIONS, catalog.INDEXES), catalog.compile_program)


def file_inputs(data, suite, index):
    test = data["tests"][index]
    grid = suite == files.GRID
    setup, op = test["operations"]
    gate = eligible(data, test)
    if (set(test) != {"description", "operations"} or gate["gate"] != "candidate"
            or "single" not in gate["ordinary"] or op["object"] != ("bucket0" if grid else "collection0")
            or set(op) != {"name", "object", "arguments", "expectError"}):
        raise ValueError("unexpected file or mapReduce test")
    skip = int(grid and index == 1)
    fault = setup["arguments"]["failPoint"]
    command, = fault["data"]["failCommands"]
    control = {"configureFailPoint": "failCommand", "mode": {"skip": 1} if skip else {"times": 1},
               "data": {"failCommands": [command], "writeConcernError": model.ERROR}}
    if setup != {"name": "failPoint", "object": "testRunner",
                 "arguments": {"client": "client0", "failPoint": control}}:
        raise ValueError("unknown file or mapReduce failure")
    return {"suite": suite, "testIndex": index, "operation": op["name"], "arguments": op["arguments"],
            "command": command, "concern": fault["data"]["writeConcernError"], "skip": skip}


def file_examples(root):
    for suite in (files.GRID, files.MAP):
        name = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())
        grid = suite == files.GRID
        actors = [{"client": {"id": "client0", "useMultipleMongoses": False}},
                  {"database": {"id": "database0", "client": "client0", "databaseName": model.DATABASE}}]
        if grid:
            actors.append({"bucket": {"id": "bucket0", "database": "database0"}})
            collections = {"fs.files": [files.SEED], "fs.chunks": []}
        else:
            actors.append({"collection": {"id": "collection0", "database": "database0", "collectionName": "coll"}})
            collections = {"coll": files.INPUT}
        source = [{"databaseName": model.DATABASE, "collectionName": coll, "documents": records}
                  for coll, records in collections.items()]
        if data["createEntities"] != actors or decode(data["initialData"]) != source:
            raise ValueError("unknown file or mapReduce input")
        for index, test in enumerate(data["tests"]):
            vector = file_inputs(data, suite, index)
            skip, command = vector["skip"], vector["command"]
            op = test["operations"][-1]
            plan = files.compile_program(vector)
            call, = (s for s in plan.steps if model.INJECT in s.rules)
            response = call.expect.fields
            if (call.request.get("concernEvent", 0) != skip or len(response["events"]) != skip + 1
                    or response["events"][skip]["name"] != command or response["success"] is not False
                    or "beforeConcern" not in response):
                raise ValueError("incorrect failure location")
            if op["name"] == "upload":
                status, = (s for s in plan.steps if "client.grid_wc_status" in s.rules)
                if response["status"] == 0 or not status.expect.fields["hasError"]:
                    raise ValueError("upload must fail on close and expose the stream error")
                response = status.expect.fields
                scope = "streamStatus"
            else:
                scope = "bucketDelete" if op["name"] == "delete" else "fileCommands" if grid else "mapWriteCommand"
            issue = response["error"].fields
            if issue["writeConcern"] is not True or op["expectError"] != {"errorCode": int(issue["code"])}:
                raise ValueError("missing file or mapReduce acknowledgement error")
            yield vector, {"suite": name, "testIndex": index, "status": "checked", "history": plan.name,
                           "assertions": ["injectConcern", scope]}
