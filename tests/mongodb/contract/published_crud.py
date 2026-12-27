"""Retain only the inputs of the original offline CRUD audits."""

import json

from examples import implies
from mongo80 import crud_programs
from unified import eligible


def observer(data, test):
    """Constrain the monitored callbacks before interpreting any CRUD audit labels."""
    if "expectEvents" not in test:
        return
    group, = test["expectEvents"]
    client, = (item["client"] for item in data["createEntities"]
               if item.get("client", {}).get("id") == group["client"])
    if set(group) != {"client", "events"} or "ignoreCommandMonitoringEvents" in client:
        raise ValueError("unreviewed CRUD event scope")
    sequence = []
    for raw in group["events"]:
        name, = raw
        sequence.append(name)
    started = "commandStartedEvent"
    pair = [started, "commandSucceededEvent"]
    if not ((client["observeEvents"] == [started] and all(e == started for e in sequence))
            or client["observeEvents"] == sequence == pair):
        raise ValueError("unreviewed CRUD callback order")


def program(suite, i, data):
    test = data["tests"][i]
    gate = eligible(data, test)
    if gate["gate"] != "candidate":
        raise ValueError("unreviewed CRUD program gate")
    actors = {}
    for entity in data["createEntities"]:
        [(kind, options)] = entity.items()
        if options["id"] in actors:
            raise ValueError("duplicate CRUD entity")
        actors[options["id"]] = kind, options
    operation = test["operations"][-1]
    kind, actor = actors[operation["object"]]
    initial = data.get("initialData", [])
    client, level = actor, None
    replica = "single" not in gate["ordinary"]
    if operation["name"] == "clientBulkWrite":
        if kind != "client":
            raise ValueError("expected client for bulkWrite")
    else:
        if kind != "collection":
            raise ValueError("expected collection for CRUD call")
        role, db = actors[actor["database"]]
        if role != "database":
            raise ValueError("unbound input database")
        role, client = actors[db["client"]]
        if role != "client" or initial and (initial[0]["databaseName"] != db["databaseName"]
                                            or initial[0]["collectionName"] != actor["collectionName"]):
            raise ValueError("unrecognized input collection")
        for step in test["operations"][:-1]:
            owner = actor["id"] if step["name"] == "createIndex" else db["id"]
            if step["object"] != owner:
                raise ValueError("setup and operation on different entities")
        options = actor.get("collectionOptions", {})
        if set(options) - {"readConcern"}:
            raise ValueError("unsupported collection defaults")
        level = options.get("readConcern", {}).get("level")
        replica |= level is not None
    if replica and "replicaset" not in gate["ordinary"]:
        raise ValueError("replica profile unavailable")
    steps = []
    for step in test["operations"]:
        if set(step) - {"name", "object", "arguments", "expectResult", "expectError"}:
            raise ValueError("unsupported operation metadata")
        steps.append({"name": step["name"], "arguments": step["arguments"]})
    vector = {"suite": suite, "testIndex": i, "profile": "replica" if replica else "standalone",
              "initial": initial, "steps": steps, "default": client.get("uriOptions"), "level": level}
    plan = crud_programs.published(vector)
    successes = [ev["commandSucceededEvent"] for group in test.get("expectEvents", [])
                 for ev in group["events"] if "commandSucceededEvent" in ev]
    checks = [{"commandName": ev["name"], "reply": ev["reply"]} for call in plan.steps
              for ev in call.expect.fields.get("succeeded", [])]
    implies(successes, checks, plan.name + ".succeeded")
    return vector, plan.name, bool(successes)


def promote(root, audits):
    folder = root / "src/libmongoc/tests/json/crud/unified"
    cache = {}
    for row in audits:
        suite = row["suite"]
        if row["status"] != "checked" or "/" in suite:
            continue
        if suite not in cache:
            cache[suite] = json.loads((folder / (suite + ".json")).read_text())
        vector, history, counts = program(suite, row["testIndex"], cache[suite])
        row["history"] = history
        if counts and "replyFields" not in row["assertions"]:
            row["assertions"].append("replyFields")
        yield vector
