"""Source audit of the C driver's own unified runner examples."""

import json

from examples import asserted
from mongo80 import runner_cases as model
from mongo80.terms import Bind, IfPresent, Kind, Ref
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
    if suite in (model.CURSOR, model.FAILED):
        client["observeEvents"] = [START, "commandSucceededEvent", "commandFailedEvent"]
    if suite == model.STORE:
        client["storeEventsAsEntities"] = [{"id": plan.store, "events": list(plan.event_types)}]
    collection = "test" if suite == model.FAILED else "coll0"
    setup = [{"client": client}, {"database": {"id": "database0", "client": "client0", "databaseName": db}},
             {"collection": {"id": "collection0", "database": "database0", "collectionName": collection}}]
    initial = [{"collectionName": collection, "databaseName": db, "documents": seed.get("documents", [])}]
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


def cursor(data, plan):
    test = source(data, model.CURSOR, 0, plan)
    opened, primed, first, second, third, closed = plan.steps[-7:-1]
    if (opened.request.get("database") != plan.steps[0].request["database"]
            or not opened.request["keepCursor"] or not opened.expect.fields["success"]
            or first.expect.fields["row"] != primed.expect.fields["row"]
            or first.request["api"] != "mongoc_cursor_current" or closed.request["api"] != "mongoc_cursor_destroy"
            or first.expect.fields["events"] or second.expect.fields["events"]
            or not all(step.expect.fields["advanced"] for step in (primed, second, third))):
        raise ValueError("unverified saved cursor position")
    args = {"filter": opened.request["filter"], **opened.request["opts"]}
    operations = [{"name": "createFindCursor", "object": "collection0", "arguments": args,
                   "saveResultAsEntity": "cursor0"}]
    operations.extend({"name": "iterateUntilDocumentOrError", "object": "cursor0", "expectResult": s.expect.fields["row"]}
                      for s in (first, second, third))
    operations.append({"name": "close", "object": "cursor0"})

    events = []
    private = opened.request["collection"]
    handle = Ref("runnerCursor", Kind.LIVE_CURSOR)
    array = {"$$type": "array"}
    for step in (primed, third, closed):
        started, finished = step.expect.fields["callbacks"]
        name = step.command
        command, = step.expect.fields["events"]
        if (started["phase"] != "started" or finished["phase"] != "succeeded"
                or started["calls"]["mongoc_apm_command_started_get_command"] != command["command"]
                or command["database"] != model.DATABASE):
            raise ValueError("missing cursor command pair")
        sent = command["command"].fields
        reply = finished["calls"]["mongoc_apm_command_succeeded_get_reply"].fields
        documented = {"commandName": name}
        if name == "killCursors":
            if sent != {"killCursors": private, "cursors": [handle]} or reply["cursorsKilled"] != IfPresent([handle]):
                raise ValueError("wrong cursor destruction")
            documented["command"] = {"killCursors": "coll0", "cursors": array}
            expected = {"cursorsKilled": {"$$unsetOrMatches": array}}
        else:
            batch = "firstBatch" if name == "find" else "nextBatch"
            result = reply["cursor"].fields
            if type(result[batch]) is not list or result["ns"] != model.DATABASE + "." + private:
                raise ValueError("unverified cursor batch")
            if name == "find":
                if sent["find"] != private or result["id"] != Bind(handle.name, handle.kind):
                    raise ValueError("missing initial cursor identity")
                documented["command"] = {"find": "coll0", **args}
                asserted({"find": private, **args}, command["command"])
                documented["databaseName"] = model.DATABASE
            elif name == "getMore" and sent["getMore"] == result["id"] == handle and sent["collection"] == private:
                documented["command"] = {"getMore": {"$$type": "long"}, "collection": "coll0"}
            else:
                raise ValueError("inconsistent cursor continuation")
            expected = {"cursor": {"id": {"$$type": "long"}, "ns": {"$$type": "string"}, batch: array}}
        events.extend([{START: documented}, {"commandSucceededEvent": {"commandName": name, "reply": expected}}])
    if test["operations"] != operations or test["expectEvents"] != [{"client": "client0", "events": events}]:
        raise ValueError("changed cursor program")
    return ["createFindCursor", "rows", "close", "commandEvents"]


def rejected_find(data, plan):
    test = source(data, model.FAILED, 1, plan)
    call = plan.steps[-2]
    fields = call.expect.fields
    started, failure = fields["callbacks"]
    event, = fields["events"]
    if (fields["success"] or fields["rows"] or "error" not in fields
            or started["phase"] != "started" or failure["phase"] != "failed"
            or event["name"] != "find" or call.request["filter"] != event["command"].fields["filter"]):
        raise ValueError("unverified find failure")
    args = {"filter": call.request["filter"]}
    op = {"name": "find", "object": "collection0", "arguments": args, "expectError": {"isError": True}}
    events = [{START: {"commandName": "find", "databaseName": event["database"], "command": {"find": "test", **args}}},
              {"commandFailedEvent": {"commandName": "find"}}]
    if test["operations"] != [op] or test["expectEvents"] != [{"client": "client0", "events": events}]:
        raise ValueError("unreviewed failed find")
    return ["operationError", "commandEvents"]


def idle_pool(data, plan):
    entity = {"client": {"id": "client0", "useMultipleMongoses": True}}
    operation = {"name": model.IDLE, "object": "testRunner", "arguments": {"client": "client0", "connections": 0}}
    test, = data["tests"]
    if (set(data) != {"description", "schemaVersion", "createEntities", "tests"}
            or data["createEntities"] != [entity] or set(test) != {"description", "operations"}
            or eligible(data, test)["gate"] != "candidate"
            or json.dumps(test["operations"], sort_keys=True) != json.dumps([operation], sort_keys=True)
            or [s.request for s in plan.steps] != [{"api": "mongoc_client_pool_new_with_error"},
                                                   {"api": "mongoc_client_pool_destroy"}]):
        raise ValueError("expected an unused pool and a zero checkout assertion")
    return ["noConnection"]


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
    plan = model.cursor()
    yield record(model.CURSOR, 0, plan, cursor(series(model.CURSOR, root), plan))
    plan = model.rejected_find()
    yield record(model.FAILED, 1, plan, rejected_find(series(model.FAILED, root), plan))
    plan = model.idle_pool()
    yield record(model.IDLE, 0, plan, idle_pool(series(model.IDLE, root), plan))
