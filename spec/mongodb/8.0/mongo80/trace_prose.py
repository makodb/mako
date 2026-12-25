"""Client trace relationships in the driver prose, independent of an exporter."""

from . import fail_points, server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains

SUITE = "trace-client"
SOURCE = "drivers/open-telemetry/tests/README.md"
ENABLED = "OTEL_JAVA_INSTRUMENTATION_MONGODB_ENABLED"
PAYLOAD = "OTEL_JAVA_INSTRUMENTATION_MONGODB_QUERY_TEXT_MAX_LENGTH"
APP = "trace-private-checkout"
DB = "traces"
COLLECTION = "items"
CASES = {
    "off": (1, "find"), "on": (1, "find"), "registered": (1, "find"),
    "payload": (2, "find"), "omitted": (2, "find"), "explicit": (2, "find"),
    "siblings": (3, "getMore"), "cursor": (4, "getMore"), "command_cursor": (4, "getMore"),
    "network": (5, "find"), "server": (6, "find"), "retry": (10, "find"),
    "insert": (11, "insert"), "selection": (11, "insert"), "checkout": (11, "find"),
    "transaction": (12, "insert"), "monitor": (13, "insert"),
}
INSERT_LOGS = ["Server selection started", "Server selection succeeded", "Checkout started",
               "Connection checked out", "Connection checked in"]


def history(name):
    number, command = CASES[name]
    profile = server_faults.PROFILE if number in (3, 12) else fail_points.PROFILE
    first = "find" if number in (3, 4) else command
    req = {"observer": "java", "case": number, "database": DB, "collection": COLLECTION,
           "registry": True, "environment": {}, "retryReads": True, "action": name}
    expect = {"result": "ok", "commands": [first]}
    if number == 1:
        if name != "registered":
            req.update(registry=False, environment={ENABLED: "true" if name == "on" else "false"})
        expect.update(traced=name != "off")
    elif number == 2:
        if name == "explicit":
            req["payload"] = True
        else:
            req["environment"][ENABLED] = "true"
            if name == "payload":
                req["environment"][PAYLOAD] = "1024"
        expect.update(traced=True, payload=name != "omitted")
    elif number in (3, 4):
        req.update(documents=[{"_id": i} for i in range(3)], batchSize=2)
        expect.update(count=3, commands=["find", "getMore"], cursorExchange=True)
        if number == 3:
            expect.update(commands=["find", "getMore", "commitTransaction"], siblings=True)
        else:
            expect.update(commandCursor=True)
            if name == "cursor":
                expect.update(operationCursor=True)
    elif number in (5, 6, 10):
        req["retryReads"] = number != 5
        error = {"closeConnection": True} if number == 5 else {"errorCode": 2 if number == 6 else 91}
        req.update(install=server_retries.fail("find", **error), off=server_faults.OFF)
        expect.update(faults=1)
        if number == 5:
            expect.update(result="network", commandError=True, operationError=True)
        elif number == 6:
            expect.update(result="server", status="2", operationError=True)
        else:
            expect.update(commands=["find", "find"], attempts=True,
                          logs=[["find-started", "attempt1"], ["find-failed", "attempt1"],
                                ["find-started", "attempt2"], ["find-succeeded", "attempt2"]])
    elif name == "selection":
        req["selectionMS"] = 500
        expect.update(result="selection", commands=[], logs=[["waiting", "operation"],
                                                            ["Server selection failed", "operation"]])
    elif name == "checkout":
        req.update(appName=APP, retryReads=False, heartbeatMS=10000,
                   install=server_retries.fail("saslContinue", closeConnection=True, appName=APP),
                   off=server_faults.OFF)
        expect.update(result="failed", commands=[], faults=1, logs=[["Checkout started", "operation"],
                                                                    ["Checkout failed", "operation"]])
    elif number in (11, 12):
        expect.update(logs=[[label, "operation"] for label in INSERT_LOGS])
        if number == 12:
            expect.update(commands=["insert", "commitTransaction"], nested=True,
                          commandLogs=[["insert-started", "attempt1"], ["insert-succeeded", "attempt1"]])
    else:
        expect.update(heartbeat=True, isolated=True, traced=True)
    if name in ("insert", "monitor", "transaction"):
        expect.update(stored=[{"_id": 1}])
    step = Check(command, req, ("client.trace_" + name,), Contains(expect))
    return Program("trace_" + name, (step,), profile, SUITE, number)


def histories():
    return [history(name) for name in CASES]
