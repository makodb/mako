"""Interpret the published one-shot find faults as private peer inputs."""

import json

from examples import implies
from mongo80 import implicit_reads as model
from unified import eligible


def audit(case, data):
    test = data["tests"][case.index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("unreviewed find retry profile")
    client, database, *collections = data["createEntities"]
    setup, find = test["operations"]
    docs, selector = case.source()
    initial, = (s for s in data["initialData"] if s["collectionName"] == case.collection)
    target, = (e["collection"] for e in collections if e["collection"]["id"] == find["object"])
    entity = {"id": find["object"], "database": "database0", "collectionName": case.collection}
    if case.level:
        entity["collectionOptions"] = {"readConcern": {"level": case.level}}
    if (client != {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"], "useMultipleMongoses": False}}
            or database != {"database": {"id": "database0", "client": "client0", "databaseName": case.database}}
            or initial != {"databaseName": case.database, "collectionName": case.collection, "documents": docs}
            or entity != target):
        raise ValueError("unknown implicit session entities")
    plan, script = case.compile()
    cmd, = plan.steps
    fail = {"configureFailPoint": "failCommand", "mode": {"times": 1},
            "data": {"failCommands": ["find"], "errorCode": script[0][1]["code"]}}
    if (setup != {"name": "failPoint", "object": "testRunner", "arguments": {"client": "client0", "failPoint": fail}}
            or set(find) != {"name", "object", "arguments", "expectResult"} or find["name"] != "find"
            or find["arguments"] != {"filter": selector}):
        raise ValueError("unknown implicit read fault or operation")
    fields = cmd.expect.fields
    if fields["success"] is not True or not plan.retry_reads:
        raise ValueError("missing retryable find")
    implies(find["expectResult"], fields["rows"], case.name + ".result")
    group, = test["expectEvents"]
    if set(group) != {"client", "events"} or group["client"] != "client0":
        raise ValueError("unknown implicit observer")
    for observed, predicted in zip(group["events"], fields["events"], strict=True):
        event = {"commandName": predicted["name"], "databaseName": predicted["database"],
                 "command": predicted["command"]}
        implies(observed, {"commandStartedEvent": event}, case.name + ".events")
    return {"suite": case.suite, "testIndex": case.index, "status": "checked", "history": case.name,
            "assertions": ["peerError", "commandEvents", "rows"]}


def extract(root):
    for case in model.CASES:
        path = root / "src/libmongoc/tests/json" / (case.suite + ".json")
        yield audit(case, json.loads(path.read_text()))
