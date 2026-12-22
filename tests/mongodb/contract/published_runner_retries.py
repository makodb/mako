"""Audit the runner's retry examples independently of the feature suites."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import runner_retries as model, retry_writes as writes
from mongo80.terms import IfPresent, Labels, check
from published_retry_writes import audit, inputs
from published_runner import series
from unified import eligible


def actors(data, read):
    db = model.READ_DB if read else writes.DATABASE
    option = "retryReads" if read else "retryWrites"
    entities = []
    for i in ("0", "1"):
        client = {"id": "client" + i, "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}
        if i == "1":
            client["uriOptions"] = {option: False}
        entities.append({"client": client})
    for i in ("0", "1"):
        entities.append({"database": {"id": "database" + i, "client": "client" + i, "databaseName": db}})
    for i in ("0", "1"):
        entities.append({"collection": {"id": "collection" + i, "database": "database" + i, "collectionName": "coll"}})
    docs = model.seed(3 if read else 2)
    if (entities != data["createEntities"] or data["initialData"] != [
            {"databaseName": db, "collectionName": "coll", "documents": docs}]):
        raise ValueError("unrecognized retry clients or fixture")
    for test in data["tests"]:
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
                or set(test) - {"description", "operations", "runOnRequirements", "expectEvents" if read else "outcome"}):
            raise ValueError("unreviewed retry profile")


def interruption(call, owner, actions):
    first = actions[0]
    if actions != [first] * len(actions):
        raise ValueError("mixed interruption types")
    data = {"failCommands": [call.command]}
    if first == "close":
        data["closeConnection"] = True
    elif type(first) is int:
        data["errorCode"] = first
    elif "error" in first:
        error = first["error"]
        data.update(errorCode=error["code"], errorLabels=error["errorLabels"])
    else:
        data.update(first["append"])
    fault = {"configureFailPoint": "failCommand", "mode": {"times": len(actions)}, "data": data}
    return {"name": "failPoint", "object": "testRunner", "arguments": {"client": owner, "failPoint": fault}}


def read(plan, test):
    seed, call = plan.steps
    owner = "client0" if plan.retry_reads else "client1"
    result = call.expect.fields
    actions = call.request["readFaults"]
    if (result["readFaultsApplied"] != actions or seed.request["documents"] != model.seed(3)
            or call.request["collection"] != seed.request["collection"]):
        raise ValueError("missing retryable read setup")
    op = {"name": call.command, "object": "collection" + owner[-1]}
    args = {}
    if call.command == "listDatabases":
        op["object"] = owner
    elif call.command == "find":
        args = {"filter": call.request["filter"], **call.request["opts"]}
    else:
        args = {"pipeline": call.request["pipeline"]}
    if args:
        op["arguments"] = args
    flag = "operationStatus"
    if result["success"]:
        require_success(call)
        if args:
            flag = "rows"
            op["expectResult"] = result["rows"]
    else:
        if not result["error"].fields["streamSocket"] or result["rows"]:
            raise ValueError("missing socket failure")
        flag = "readError"
        op["expectError"] = {"isError": True}
    events = []
    for event in result["events"]:
        if event["name"] != call.command or event["database"] != ("contract" if args else "admin"):
            raise ValueError("mismatched read target")
        implies({call.command: call.request["collection"] if args else 1, **args}, event["command"], "read command")
        started = {"command": {call.command: "coll" if args else 1, **args}}
        if args:
            started["databaseName"] = model.READ_DB
        events.append({"commandStartedEvent": started})
    # The controller uses client0 even when the operation is observed on client1.
    if (test["operations"] != [interruption(call, "client0", actions), op]
            or test["expectEvents"] != [{"client": owner, "events": events}]):
        raise ValueError("changed read operation or attempts")
    return ["faultPlacement", flag, "commandEvents"]


def insert(plan, test):
    seed, call, final = plan.steps
    result = call.expect.fields
    actions = call.request["writeFaults"]
    owner = "client0" if plan.retry_writes else "client1"
    if (actions != result["writeFaultsApplied"] or seed.request["documents"] != model.seed(2)
            or len({step.request["collection"] for step in plan.steps}) != 1):
        raise ValueError("invalid write setup or interruption")
    op = {"object": "collection" + owner[-1]}
    if "documents" in call.request:
        require_success(call)
        ids = result["reply"].fields["insertedIds"]
        if not isinstance(ids, IfPresent):
            raise ValueError("missing insert id constraints")
        op.update(name="insertMany", arguments={"documents": call.request["documents"], **call.request["opts"]},
                  expectResult={"$$unsetOrMatches": {"insertedIds": {"$$unsetOrMatches": ids.pattern}}})
        flag = "writeResult"
    else:
        labels = result["reply"].fields["errorLabels"]
        if result["success"] is not False or "error" not in result:
            raise ValueError("missing write failure")
        if plan.retry_writes:
            if labels != Labels((model.LABEL,)):
                raise ValueError("missing retryable write label")
            error = {"errorLabelsContain": list(labels.required)}
        else:
            if labels != IfPresent(Labels((), (model.LABEL,))):
                raise ValueError("unchecked disabled retry label")
            error = {"errorLabelsOmit": list(labels.pattern.forbidden)}
        op.update(name="insertOne", arguments={"document": call.request["document"]}, expectError=error)
        flag = "writeError"
    if test["operations"] != [interruption(call, owner, actions), op]:
        raise ValueError("unexpected insert operation")
    require_success(final)
    check([{"databaseName": writes.DATABASE, "collectionName": "coll", "documents": final.expect.fields["rows"]}],
          test["outcome"], {}, "runner insert outcome")
    return ["faultPlacement", flag, "finalDocuments"]


def write_example(data, index):
    projected = deepcopy(data)
    projected["createEntities"] = projected["createEntities"][::2]
    return inputs(projected, "findOneAndUpdate", index)


def extract(root):
    suite = "findOneAndUpdate"
    path = root / "src/libmongoc/tests/json" / (writes.PREFIX + suite + ".json")
    baseline = json.loads(path.read_text())
    for name in ("poc-retryable-reads", "poc-retryable-writes"):
        data = series(name, root)
        reading = name.endswith("reads")
        actors(data, reading)
        for i, test in enumerate(data["tests"]):
            if reading:
                plan = model.read(i)
                checked = read(plan, test)
            elif i < 3:
                # Validate both published input sets. Omitting returnDocument
                # selects the same preimage as an explicit Before.
                vector = write_example(data, i)
                plan = writes.compile_program(vector)
                if plan != writes.compile_program(inputs(baseline, suite, i)):
                    raise ValueError("runner write needs a separate execution")
                checked = audit(plan, test)
            else:
                plan = model.insert(i)
                checked = insert(plan, test)
            yield {"suite": "unified/" + name, "testIndex": i, "history": plan.name, "status": "checked",
                   "assertions": checked}
