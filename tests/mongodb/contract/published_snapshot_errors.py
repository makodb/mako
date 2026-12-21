"""Extract only the input side of the published server rejection examples."""

import json

from examples import implies
from mongo80 import snapshot_errors as model
from unified import eligible


def example(data, suite, i):
    test = data["tests"][i]
    source, = data["initialData"]
    declarations = [
        {"client": {"id": "client0", "observeEvents": ["commandStartedEvent", "commandFailedEvent"]}},
        {"database": {"id": "database0", "client": "client0", "databaseName": source["databaseName"]}},
        {"collection": {"id": "collection0", "database": "database0", "collectionName": source["collectionName"]}},
        {"session": {"id": "session0", "client": "client0", "sessionOptions": {"snapshot": True}}},
    ]
    profile = "single" if suite == model.STANDALONE else "replicaset"
    gate = eligible(data, test)
    if data["createEntities"] != declarations or gate["gate"] != "candidate" or profile not in gate["ordinary"]:
        raise ValueError("unrecognized snapshot rejection setup")
    op, = test["operations"]
    obj = {"listDatabases": "client0", "listCollections": "database0", "runCommand": "database0"}
    if (set(op) != {"name", "object", "arguments", "expectError"}
            or op["object"] != obj.get(op["name"], "collection0")):
        raise ValueError("unexpected rejection operation")
    vector = {"suite": suite, "testIndex": i, "documents": source["documents"],
              "method": op["name"], "arguments": op["arguments"]}
    plan = model.program(vector)
    call, = (step for step in plan.steps if model.RULE in step.rules)
    fields = call.expect.fields
    if (op["expectError"] != {"isError": True, "isClientError": False} or fields["success"] is not False
            or fields["error"].fields["domain"] != "server"):
        raise ValueError("snapshot server failure required")
    group, = test["expectEvents"]
    start, failure = group["events"]
    first, last = fields["callbacks"]
    if (group["client"] != "client0" or set(group) != {"client", "events"}
            or first["phase"] != "started" or last["phase"] != "failed"):
        raise ValueError("unexpected snapshot rejection callback order")
    cmd = first["calls"]["mongoc_apm_command_started_get_command"]
    name = call.command
    target = cmd.fields[name]
    if isinstance(target, str):
        if target != call.request["collection"]:
            raise ValueError("unknown snapshot rejection collection")
        target = source["collectionName"]
    mapped = {**cmd.fields, name: target}
    implies(start, {"commandStartedEvent": {"command": mapped}}, plan.name + ".started")
    implies(failure, {"commandFailedEvent": {"commandName": last["calls"]["mongoc_apm_command_failed_get_command_name"]}},
            plan.name + ".failed")
    return vector, plan.name


def extract(root):
    for suite in (model.STANDALONE, model.UNSUPPORTED):
        path = model.PREFIX + suite
        data = json.loads((root / "src/libmongoc/tests/json" / (path + ".json")).read_text())
        for index, _ in enumerate(data["tests"]):
            row, name = example(data, suite, index)
            yield row, {"suite": path, "testIndex": index, "status": "checked", "history": name,
                        "assertions": ["serverError", "commandEvents"]}
