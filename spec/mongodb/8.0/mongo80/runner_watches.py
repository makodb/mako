"""Cluster scope and consecutive single-row resumptions in the runner examples."""

from dataclasses import replace

from . import watch_resume, watch_scope
from .client import Call
from .terms import Contains, ok, require


SECOND = "globalDb0Collection1"
REMOTE = "globalDb1Collection0"
FIRST = "globalCollection0"


def inputs(i):
    require(i in (0, 1), "runner watch program")
    steps = [{"name": "createChangeStream", "actor": "collection0" if i else "client0",
              "arguments": {"pipeline": [], **({"batchSize": 1} if i else {})}}]
    changes = ([(FIRST, {"x": j}) for j in (1, 2, 3)] if i else
               [(SECOND, {"x": 1}), (REMOTE, {"y": 1}), (FIRST, {"z": 1})])
    steps.extend({"name": "insertOne", "actor": owner, "arguments": {"document": doc}}
                 for owner, doc in changes)
    steps.extend({"name": "iterateUntilDocumentOrError", "actor": "changeStream0", "arguments": {}}
                 for _ in changes)
    row = {"suite": "-runner", "testIndex": i, "steps": steps}
    if i:
        row["fault"] = {"configureFailPoint": "failCommand", "mode": {"times": 2},
                        "data": {"failCommands": ["getMore"], "closeConnection": True}}
    return row


def program(i):
    row = inputs(i)
    plan, offsets = watch_resume.consecutive(row) if i else watch_scope.scoped(row)
    # Recreate all three empty source namespaces before opening the watch.
    # The feature suite's shared initializer creates only the first one.
    seed, writer, *steps = plan.steps
    collection = seed.request["collection"]
    extra = []
    for db, name in (("contract", collection + "_other"), ("contract_other", collection)):
        cmd = {"create": name}
        request = {**seed.request, "clientSlot": 1, "database": db, "collection": name, "command": cmd}
        event = {"database": db, "name": "create", "command": Contains(cmd)}
        result = Contains({"success": True, "events": [event], "reply": ok()}, ("error",))
        extra.append(Call((*seed.rules, watch_scope.ACTOR), "create", request, result))
    return replace(plan, steps=(seed, writer, *extra, *steps)), [x + len(extra) for x in offsets]
