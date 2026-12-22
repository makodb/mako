"""Project acknowledged C replies into the published CRUD runner results."""

from copy import deepcopy

from examples import implies, require_success
from mongo80 import collection_bulk, estimated, runner_crud as model, update_programs
from mongo80.terms import check
from published_runner import series
from unified import eligible


DB = "crud-tests"
ACTORS = ("collection0", "collection1", "collection1", "collection2", "database1")
METHODS = ("bulkWrite", "insertMany", "replaceOne", "aggregate", "aggregate")


def fixture(data):
    entities = [{"client": {"id": "client0", "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": "client0", "databaseName": DB}},
                {"database": {"id": "database1", "client": "client0", "databaseName": "admin"}}]
    for i in range(3):
        coll = {"id": "collection" + str(i), "database": "database0", "collectionName": "coll" + str(i)}
        if i == 2:
            coll["collectionOptions"] = {"readConcern": {"level": "majority"}}
        entities.append({"collection": coll})
    if data["createEntities"] != entities:
        raise ValueError("unreviewed CRUD defaults")
    for name, item in zip(("coll0", "coll1", "coll2", "aggregate_out"), data["initialData"], strict=True):
        if item != {"collectionName": name, "databaseName": DB, "documents": item["documents"]}:
            raise ValueError("unreviewed CRUD collection")


def inputs(data, i, test):
    op, = test["operations"]
    gate = eligible(data, test)
    keys = {"description", "operations"}
    if i >= 3:
        keys.add("runOnRequirements")
    if i != 4:
        keys.add("outcome")
    if i in (2, 3):
        keys.add("expectEvents")
    operation = {"object", "name", "arguments"}
    if i != 3:
        operation.add("expectResult" if i in (0, 4) else "expectError")
    if (gate["gate"] != "candidate" or ("replicaset" if i >= 3 else "single") not in gate["ordinary"]
            or op["object"] != ACTORS[i] or op["name"] != METHODS[i]
            or set(test) != keys or set(op) != operation):
        raise ValueError("unrecognized runner CRUD input")
    initial = [data["initialData"][j] for j in ((0,), (1,), (1,), (2, 3), ())[i]]
    return {"testIndex": i, "method": op["name"], "arguments": op["arguments"],
            "initial": initial, "level": "majority" if i == 3 else None}


def reuse(row, updates, reads):
    args = row["arguments"]
    if row["testIndex"] == 2:
        case = {"suite": "replaceOne-validation", "method": row["method"], "testIndex": 0,
                "documents": row["initial"][0]["documents"], "arguments": args}
        if case not in updates:
            raise ValueError("no corresponding replaceOne program")
        return update_programs.published(case)
    case = {"suite": "db-aggregate", "testIndex": 0, "pipeline": args["pipeline"], "options": {}}
    if set(args) != {"pipeline"} or case not in reads:
        raise ValueError("no corresponding session projection")
    return estimated.session_case(case)


def audit(plan, row, test):
    i = row["testIndex"]
    op, = test["operations"]
    read = plan.steps[-1]
    require_success(read)
    if i == 4:
        if read.request["database"] != "admin":
            raise ValueError("wrong aggregate database")
        check(read.expect.fields["rows"], op["expectResult"], {}, "session projection")
        return ["projectedRows"]
    target = row["initial"][-1]
    if i == 0:
        execute, = (s for s in plan.steps if s.request["api"] == collection_bulk.PREFIX + "execute")
        require_success(execute)
        result = collection_bulk.unified_result(execute.expect.fields["reply"])
        # The C runner bulk projection has upsertedIds but no insertedIds.
        expected = deepcopy(op["expectResult"])
        ids = {str(n): request["insertOne"]["document"]["_id"]
               for n, request in enumerate(row["arguments"]["requests"]) if "insertOne" in request}
        if expected.pop("insertedIds") != {"$$unsetOrMatches": ids}:
            raise ValueError("unexpected bulk insert identifier requirement")
        check(result, expected, {}, "bulk counters and upserts")
        checked = ["resultCounts"]
    elif i == 1:
        call = plan.steps[-2]
        fields = call.expect.fields
        reply = fields["reply"].fields
        if fields["success"] or fields["error"].fields["code"] != 11000 or len(reply["writeErrors"]) != 1:
            raise ValueError("missing partial insert result")
        # result_from_insert_many in the C runner zeroes unrelated counts.
        partial = {**dict.fromkeys(collection_bulk.COUNTS, 0), "insertedCount": reply["insertedCount"], "upsertedIds": {}}
        if op["expectError"] != {"expectResult": {"$$unsetOrMatches": partial}}:
            raise ValueError("unexpected unordered insert error")
        checked = ["partialCounts"]
    elif i == 2:
        fields = plan.steps[-2].expect.fields
        if (fields["success"] or not fields["error"].fields["invalidArgument"] or fields["events"]
                or op["expectError"] != {"isClientError": True} or test["expectEvents"] != [{"client": "client0", "events": []}]):
            raise ValueError("expected silent client rejection")
        checked = ["clientFailure", "noEvents"]
    else:
        _, created, aggregate, read, _ = plan.steps
        require_success(created)
        require_success(aggregate)
        observed, = aggregate.expect.fields["events"]
        src, sink = aggregate.request["collection"], read.request["collection"]
        if created.request["command"] != {"create": sink} or aggregate.request["collectionReadConcern"] != "majority":
            raise ValueError("wrong output catalog or read concern")
        stages = row["arguments"]["pipeline"]
        implies({"aggregate": src, "pipeline": [*stages[:-1], {"$out": sink}], "readConcern": {"level": "majority"}},
                observed["command"], "writing pipeline")
        cmd = {"aggregate": row["initial"][0]["collectionName"], "pipeline": stages, "readConcern": {"level": "majority"}}
        event = {"commandStartedEvent": {"command": cmd, "commandName": "aggregate", "databaseName": DB}}
        if test["expectEvents"] != [{"client": "client0", "events": [event]}]:
            raise ValueError("unexpected output aggregate event")
        checked = ["operationStatus", "startedFields"]
    require_success(read)
    check([{**target, "documents": read.expect.fields["rows"]}], test["outcome"], {}, "runner CRUD outcome")
    return [*checked, "finalDocuments"]


def extract(root, updates, reads):
    data = series(model.SUITE, root)
    fixture(data)
    for i, test in enumerate(data["tests"]):
        row = inputs(data, i, test)
        shared = i in (2, 4)
        plan = reuse(row, updates, reads) if shared else model.compile_program(row)
        yield None if shared else row, {"suite": "unified/" + model.SUITE, "testIndex": i, "status": "checked",
                                        "history": plan.name, "assertions": audit(plan, row, test)}
