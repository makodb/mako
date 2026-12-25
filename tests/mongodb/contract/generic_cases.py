"""Bind each upstream generic command case to the corresponding executable projection."""

import hashlib
import json
import re


def link(test, entities, plan):
    from mongo80 import replica, fail_points, server_faults, server_routers
    from mongo80.terms import Contains, require

    step, = plan.steps
    req = step.request
    out = step.expect.fields
    profile = {fail_points.PROFILE: "single", server_faults.PROFILE: "replicaset",
               server_routers.PROFILE: "sharded", replica.BALANCED: "load-balanced"}[plan.profile]
    if "runOnRequirements" in test:
        require(any(profile in row.get("topologies", [profile]) and
                    tuple(map(int, row.get("minServerVersion", "0").split("."))) <= (8, 0, 38)
                    and row.get("serverless") != "require" for row in test["runOnRequirements"]), "topology")
    operations = test["operations"]
    if req.get("transaction"):
        wrapper, = operations
        require(wrapper["name"] == "withTransaction" and wrapper["object"] == req["session"], "session")
        operations = wrapper["arguments"]["callback"]
    if "install" in req:
        first, *operations = operations
        require(first["name"] == "failPoint" and first["arguments"]["failPoint"] == req["install"], "fault")
    if "capped" in req:
        drop, create, insert, *operations = operations
        cap = req["capped"]
        require([op["name"] for op in (drop, create, insert)] == ["dropCollection", "createCollection", "insertMany"]
                and drop["arguments"] == {"collection": cap["name"]}
                and create["arguments"] == {**drop["arguments"], **cap["options"]}
                and insert["arguments"] == {"documents": cap["documents"]}, "capped collection setup")
    first = operations[0]
    entity = entities[first["object"]]
    require(entity["databaseName"] == req["database"], "invoked database")
    defaults = {}
    if "readDefault" in req:
        defaults["readConcern"] = {"level": req["readDefault"]}
    if "writeDefault" in req:
        defaults["writeConcern"] = {"w": req["writeDefault"]}
    require(entity.get("databaseOptions", {}) == defaults and
            entities[entity["client"]].get("serverApi") == req.get("serverApi"), "database/client defaults")
    args = {"commandName": step.command, "command": req["command"], **req.get("more", {})}
    if "session" in req:
        args["session"] = req["session"]
    if "mode" in req:
        args["readPreference"] = {"mode": req["mode"]}
    if "capped" in req:
        args["cursorType"] = "tailable"
    calls = [op for op in operations if op["name"] in ("runCommand", "runCursorCommand", "createCommandCursor")]
    require(calls and calls[0] == first and len(calls) == 1 + int("repeat" in req)
            and all(op["arguments"] == args and op["object"] == first["object"] for op in calls), "command input")
    require(bool(first.get("ignoreResultAndError")) == ("result" not in out and "genericCommand" in req),
            "ignored outcome")
    if "expectError" in first:
        require(first["expectError"] == {"isClientError": True} and
                (out.get("socket") or out.get("result") == "client"), "client error assertion")
    if type(first.get("expectResult")) is list:
        require(out.get("rows") == first["expectResult"], "iteration rows")
    checkouts = [op["arguments"]["connections"] for op in operations
                 if op["name"] == "assertNumberConnectionsCheckedOut"]
    require(checkouts == out.get("checkouts", []), "pool pin counts")
    iteration = [op["expectResult"] for op in operations if op["name"] == "iterateUntilDocumentOrError"]
    if iteration:
        require(iteration == out["rows"], "iterated rows")
    for group in test.get("expectEvents", []):
        events = group["events"]
        if group.get("eventType") == "cmap":
            require([next(iter(e)).removesuffix("Event") for e in events] == out["pool"], "CMAP order")
            continue
        key = "initialPair" if group.get("ignoreExtraEvents") else "events"
        for expectation, entry in zip(events, out[key], strict=True):
            item = expectation["commandStartedEvent"]
            fields = entry.fields if type(entry) is Contains else entry
            require(item.get("commandName", fields["name"]) == fields["name"], "event order")
            for name, value in item.get("command", {}).items():
                if value == {"$$exists": False}:
                    require(name in fields["command"].absent, "forbidden command field")
                elif name in ("getMore", "cursors"):
                    require(fields.get("link"), "cursor continuity")
                elif name == "lsid":
                    require(fields.get("session") or "lsid" in fields["command"].fields, "session binding")
                else:
                    require(name in fields["command"].fields, "required command field")
    return profile


def rows(docs):
    from mongo80 import generic_commands as model
    from mongo80.terms import require
    output = []
    for kind, names, plans, seed in (("runCommand", model.COMMANDS, model.commands(), []),
                                     ("runCursorCommand", model.CURSORS, model.cursors(), model.ROWS)):
        source = model.ROOT + kind + ".json"
        text = docs[source]
        suite = json.loads(text)
        require(suite["initialData"] == [{"databaseName": model.DATABASE, "collectionName": model.COLLECTION,
                                          "documents": seed}], "initial data")
        entities = {value["id"]: value for e in suite["createEntities"] for value in e.values()}
        lines = text.splitlines()
        starts = [n for n, line in enumerate(lines, 1) if re.match('      "description":', line)]
        cases = zip(starts, starts[1:] + [len(lines)], suite["tests"], plans[:len(names)], strict=True)
        for index, (first, stop, test, plan) in enumerate(cases):
            require(index == plan.index and plan.name.endswith("_" + names[index]), "case registration")
            profile = link(test, entities, plan)
            output.append({"source": source, "first": first - 1, "last": stop - 2, "index": index,
                           "description": test["description"], "history": plan.name, "profile": profile,
                           "sha256": hashlib.sha256(json.dumps(test, separators=(",", ":")).encode()).hexdigest(),
                           "operations": [op["name"] for op in test["operations"]]})
    return output
