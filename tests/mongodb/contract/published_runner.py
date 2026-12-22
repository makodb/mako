"""Source audit of the C driver's own unified runner examples."""

import json

from examples import asserted
from mongo80 import runner_cases as model
from unified import eligible


START = "commandStartedEvent"
READY = {"connectionReadyEvent": {}}


def series(suite, root):
    return json.loads((root / "src/libmongoc/tests/json/unified" / (suite + ".json")).read_text())


def source(data, suite, index, plan):
    test = data["tests"][index]
    gate = eligible(data, test)
    seed = plan.steps[0].request
    db = seed["database"]
    client = {"id": "client0"}
    if suite in (model.TYPE, model.EXTRA, model.IGNORE, model.CMAP):
        client["useMultipleMongoses"] = True
    if suite in (model.DISTINCT, model.EXTRA):
        client["observeEvents"] = [START]
    if suite == model.TYPE:
        client["observeEvents"] = [START, "connectionReadyEvent"]
    if suite == model.CMAP:
        client["observeEvents"] = ["connectionReadyEvent", "connectionCheckedOutEvent", "connectionCheckedInEvent"]
    if suite == model.STORE:
        client["storeEventsAsEntities"] = [{"id": plan.store, "events": list(plan.event_types)}]
    setup = [{"client": client}, {"database": {"id": "database0", "client": "client0", "databaseName": db}},
             {"collection": {"id": "collection0", "database": "database0", "collectionName": "coll0"}}]
    initial = [{"collectionName": "coll0", "databaseName": db, "documents": seed.get("documents", [])}]
    keys = {"description", "operations"}
    if suite not in (model.IGNORE, model.STORE):
        keys.add("expectEvents")
    if suite == model.DISTINCT:
        keys.add("runOnRequirements")
    if (set(data) != {"description", "schemaVersion", "createEntities", "initialData", "tests"}
            or data["createEntities"] != setup or data["initialData"] != initial
            or gate["gate"] != "candidate" or "single" not in gate["ordinary"] or set(test) != keys):
        raise ValueError("invalid unified runner fixture")
    return test


def event_rows(steps):
    return [e for call in steps for e in call.expect.fields["events"]]


def command_events(group, steps, *, distinct=False):
    for raw, event in zip(group["events"], event_rows(steps), strict=True):
        body = raw[START]["command"]
        name = event["name"]
        expected = {"command": body, "commandName": name}
        if distinct:
            expected["databaseName"] = event["database"]
        if raw != {START: expected} or body[name] != "coll0":
            raise ValueError("unreviewed command-started expectation")
        asserted({**body, name: steps[0].request["collection"]}, event["command"], name, root=True)


def inserts(data, suite, index, plan):
    test = source(data, suite, index, plan)
    steps = plan.steps[1:]
    operations = []
    for i, call in enumerate(steps):
        fields = call.expect.fields
        operation = {"name": "insertOne", "object": "collection0", "arguments": {"document": call.request["document"]}}
        if model.SKIP in call.rules:
            if i != 1 or suite != model.IGNORE or set(fields) != {"events"} or call.expect.absent:
                raise ValueError("ignored result has assertions")
            operation["ignoreResultAndError"] = True
        elif not fields["success"]:
            raise ValueError("missing insert result")
        operations.append(operation)
    if operations != test["operations"]:
        raise ValueError("unexpected insert operations")
    checks = ["operationStatus"]
    if suite == model.IGNORE:
        return [*checks, "ignoreResultAndError"]
    return checks + insert_events(test["expectEvents"], suite, index, plan)


def insert_events(groups, suite, index, plan):
    if suite == model.CMAP:
        pool = [READY, {"connectionCheckedOutEvent": {}}, {"connectionCheckedInEvent": {}}]
        if groups != [{"client": "client0", "eventType": "cmap", "events": pool}]:
            raise ValueError("unreviewed CMAP group")
        return []
    commands, *pool = groups
    declaration = {"client": "client0", "events": commands["events"]}
    if suite == model.EXTRA and index < 2:
        declaration["ignoreExtraEvents"] = plan.event_limit is not None
    if suite == model.TYPE and index == 0:
        declaration["eventType"] = "command"
    if (commands != declaration or (plan.event_limit is not None and plan.event_limit != len(commands["events"]))
            or pool != ([{"client": "client0", "eventType": "cmap", "events": [READY]}] if suite == model.TYPE else [])):
        raise ValueError("changed event type or prefix")
    command_events(commands, plan.steps[1:])
    return ["commandEvents"]


def distinct(data, index, plan):
    test = source(data, model.DISTINCT, index, plan)
    _, call = plan.steps
    cmd = call.request["command"]
    args = {"fieldName": cmd["key"], "filter": cmd["query"], "comment": call.request["opts"]["comment"]}
    op = {"name": "distinct", "object": "collection0", "arguments": args,
          "expectResult": call.expect.fields["reply"].fields["values"]}
    group, = test["expectEvents"]
    if (not call.expect.fields["success"] or test["operations"] != [op]
            or group != {"client": "client0", "events": group["events"]}):
        raise ValueError("unreviewed distinct options")
    command_events(group, [call], distinct=True)
    return ["values", "commandEvents"]


def stored(data, plan):
    test = source(data, model.STORE, 0, plan)
    find = plan.steps[-2]
    fields = find.expect.fields
    operation = {"name": "find", "object": "collection0", "arguments": {"filter": find.request["filter"]},
                 "expectResult": fields["rows"]}
    if (test["operations"] != [operation] or not fields["success"]
            or [item["phase"] for item in fields["eventEntities"][plan.store]] != ["started", "succeeded"]):
        raise ValueError("unverified runner event storage")
    return ["rows", "eventEntities"]


def extract(root):
    def record(suite, index, plan, assertions):
        return {"suite": "unified/" + suite, "testIndex": index, "history": plan.name,
                "status": "checked", "assertions": assertions}
    for suite, index in model.INSERTS:
        plan = model.inserts(suite, index)
        yield record(suite, index, plan, inserts(series(suite, root), suite, index, plan))
    for index in range(len(model.COMMENTS)):
        plan = model.distinct(index)
        yield record(model.DISTINCT, index, plan, distinct(series(model.DISTINCT, root), index, plan))
    plan = model.stored()
    yield record(model.STORE, 0, plan, stored(series(model.STORE, root), plan))
