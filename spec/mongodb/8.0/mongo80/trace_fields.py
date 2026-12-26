"""Independent tracing settings, parent scope and concrete find span fields."""

from . import fail_points, trace_prose as prose, trace_samples as spans
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "trace-fields"
NAMES = ("default", "override", "context", "operation", "command", "endpoint", "document", "success",
         "kind", "transport", "omissions", "content")
LABEL = "find " + prose.DB + "." + prose.COLLECTION
COMMON = {"db.system.name": "mongodb", "db.namespace": prose.DB, "db.collection.name": prose.COLLECTION}
FIELDS = {"name", "kind", *COMMON, "db.operation.name", "db.operation.summary", "db.command.name",
          "db.query.summary", "network.transport", "server.address", "portMatches", "portValue",
          "payload", "parsed", "sameDocument", "noMetadata", "publicFields"}


def history(name):
    req = {"observer": "java", "case": 20, "database": prose.DB, "collection": prose.COLLECTION,
           "action": name, "registry": name != "default", "environment": {}}
    expect = {"result": "ok", "commands": ["find"], "count": 0}
    if name == "default":
        expect["emitted"] = False
    else:
        expect["nested"] = True
        if name == "override":
            req["environment"][prose.ENABLED] = "false"
        elif name == "context":
            req["host"] = "private-parent"
            expect["hostParent"] = True
        elif name == "kind":
            expect.update(operation=Contains({"kind": "CLIENT"}), command=Contains({"kind": "CLIENT"}))
        elif name == "operation":
            expect["operation"] = Contains({**COMMON, "name": LABEL, "db.operation.name": "find",
                                            "db.operation.summary": LABEL})
        elif name == "command":
            expect["command"] = Contains({**COMMON, "name": "find", "db.command.name": "find",
                                          "db.query.summary": LABEL})
        elif name == "endpoint":
            expect["command"] = Contains({"portMatches": True})
        elif name == "transport":
            expect["command"] = Contains({"network.transport": "tcp", "server.address": "127.0.0.1",
                                          "portValue": True})
        elif name in ("document", "omissions", "content"):
            req["payload"] = True
            attr = {"document": "sameDocument", "omissions": "noMetadata", "content": "publicFields"}[name]
            expect["command"] = Contains({"payload": True, "parsed": True, attr: True})
        else:
            require(name == "success", "registered tracing action")
            expect.update(noErrors=True, noCursor=True)
    step = Check("find", req, ("client.span_" + name,), Contains(expect))
    return Program("trace_fields_" + name, (step,), fail_points.PROFILE, SUITE, NAMES.index(name))


def histories():
    return [history(name) for name in NAMES]


def measure(name, sample):
    require(name in NAMES, "unknown span request")
    rows = sample["spans"]
    # Apply exactly the same ID and uniqueness checks as the numbered tests.
    base = spans.measure("registered", sample)
    operation = spans.unique([s for s in rows if s.get("db.operation.name") == "find"])
    command = spans.unique([s for s in rows if s.get("db.command.name") == "find"])
    host = spans.unique([s for s in rows if s["name"] == "private-parent"])
    pair = (operation, command)
    errors = {"error.type", "exception.type", "eventType", "db.response.status_code"}
    return {"result": base["result"], "commands": base["commands"], "count": sample.get("count"),
            "nested": base["traced"], "emitted": bool(rows), "hostParent": spans.child(operation, host),
            "operation": {k: v for k, v in operation.items() if k in FIELDS},
            "command": {k: v for k, v in command.items() if k in FIELDS},
            "noErrors": all(s and errors.isdisjoint(s) for s in pair),
            "noCursor": all(s and "db.mongodb.cursor_id" not in s for s in pair)}
