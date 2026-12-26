"""Compile published CMAP schedules before the observer can open a socket."""

from . import fail_points, server_faults
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Kind, Number, require


SUITE = "cmap-programs"
PATH = "drivers/connection-monitoring-and-pooling/tests/cmap-format/"
FIELDS = {"address": Kind.LOOPBACK_CLIENT, "connectionId": Kind.POSITIVE,
          "duration": Kind.NONNEGATIVE_NUMBER, "options": Kind.DOCUMENT}
EVENTS = frozenset("ConnectionPoolCreated ConnectionPoolReady ConnectionPoolCleared ConnectionPoolClosed "
                   "ConnectionCreated ConnectionReady ConnectionClosed ConnectionCheckOutStarted "
                   "ConnectionCheckOutFailed ConnectionCheckedOut ConnectionCheckedIn".split())
ARGS = {"ready": (), "close": (), "checkOut": ("thread", "label"), "checkIn": ("connection",),
        "start": ("target",), "wait": ("ms",), "waitForThread": ("target",),
        "waitForEvent": ("event", "count", "timeout"), "clear": ("interruptInUseConnections",)}
OPTIONS = {"maxPoolSize", "minPoolSize", "maxConnecting", "waitQueueTimeoutMS", "maxIdleTimeMS",
           "backgroundThreadIntervalMS", "appName"}


def name(path):
    require(path.startswith(PATH) and path.endswith(".json"), "CMAP fixture source")
    stem = path[len(PATH):-5].removeprefix("pool-")
    require(stem and stem.isascii() and all(c.isalnum() or c == "-" for c in stem), "CMAP fixture name")
    return "".join("_" + c.lower() if c.isupper() else c for c in stem).replace("-", "_")


def predicate(obj):
    # In this fixture family each wildcard occurs in a typed event field.
    fields = {}
    for key, value in obj.items():
        if value in (42, "42"):
            require(key in FIELDS, "typed CMAP wildcard")
            fields[key] = FIELDS[key]
        elif type(value) is dict:
            fields[key] = predicate(value)
        elif type(value) is int:
            fields[key] = Number(value)
        else:
            require(type(value) in (bool, str), "CMAP scalar")
            fields[key] = value
    return Contains(fields)


def schedule(operations):
    threads, joined, labels, lanes = set(), set(), set(), []
    for op in operations:
        verb = op["name"]
        require(verb in ARGS and set(op) <= {"name", *ARGS[verb]}, "registered CMAP operation")
        lane = op.get("thread", "main")
        require(lane == "main" or lane in threads - joined, "CMAP thread exists")
        lanes.append(lane)
        if verb == "start":
            require(op["target"] not in threads | {"main"}, "distinct worker")
            threads.add(op["target"])
        if verb == "waitForThread":
            require(op["target"] in threads - joined, "running CMAP worker")
            joined.add(op["target"])
        if verb == "checkOut" and "label" in op:
            require(op["label"] not in labels, "unique open label")
            labels.add(op["label"])
        if verb == "checkIn":
            require(op["connection"] in labels, "existing connection label")
            labels.remove(op["connection"])
        if verb == "waitForEvent":
            require(op["event"] in EVENTS and op["count"] > 0 and op.get("timeout", 1) > 0, "event barrier")
        if verb == "wait":
            require(type(op["ms"]) is int and 0 < op["ms"] <= 1000, "bounded CMAP delay")
    return lanes


def history(row):
    key = name(row["source"])
    integration = row["style"] == "integration"
    operations = row["operations"]
    options = row["poolOptions"]
    require(row["style"] in ("unit", "integration") and integration == ("failPoint" in row),
            "published CMAP style")
    require(set(options) <= OPTIONS and options.get("backgroundThreadIntervalMS", 1) != 0, "CMAP options")
    require(set(row["ignore"]) <= EVENTS and all(event["type"] in EVENTS for event in row["events"]),
            "CMAP event vocabulary")
    req = {"case": key, "options": options, "operations": operations, "ignore": row["ignore"],
           "prefix": len(row["events"]), "integration": integration}
    if integration:
        point = row["failPoint"]
        data = point["data"]
        require(point["configureFailPoint"] == "failCommand" and data["appName"] == options["appName"]
                and data["failCommands"] == ["isMaster", "hello"] and
                (data.get("errorCode") == 91 or data.get("blockConnection") is True), "scoped pool fault")
        req.update(install=point, off=server_faults.OFF)
    error = row.get("error")
    expected = {"lanes": schedule(operations), "scheduled": True, "addresses": True,
                "faults": Kind.POSITIVE if integration else 0,
                "events": [predicate(item) for item in row["events"]],
                "error": predicate(error) if error else None}
    rule = "client.cmap_" + key
    step = Check("hello", req, (rule,), Contains(expected))
    if error:
        alternative = Contains({**expected, "error": Contains({"type": error["type"]})})
        step = ComparedCall.alongside(Call(step.rules, "hello", req, step.expect), rule + "_type", alternative)
    if key == "create_min_size_error":
        require([e["type"] for e in row["events"]] == [
            "ConnectionPoolReady", "ConnectionCreated", "ConnectionPoolCleared", "ConnectionClosed"],
            "published order of population failure")
        ready, created, cleared, closed = expected["events"]
        procedural = Contains({**expected, "events": [ready, created, closed, cleared]})
        step = ComparedCall.alongside(Call(step.rules, "hello", req, step.expect),
                                      rule + "_establish", procedural)
    return Program("cmap_" + key, (step,), fail_points.PROFILE, SUITE, 0)


def histories(rows):
    return [history(row) for row in rows]
