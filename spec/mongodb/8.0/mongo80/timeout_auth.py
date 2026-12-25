"""Authenticated CSOT setup with no credential material in the requests."""

from . import auth_monitor, pool_events, server_faults
from .terms import Distance, Kind
from .timeout_prose import OPTIONS


SUITE = "timeout-handshakes"
POOL = "client.fault_timeout_background"
REFRESH = "client.fault_timeout_background_refresh"
CHECKOUT = "client.fault_timeout_handshake_selection"
CREATED = "connectionCreatedEvent"
CLOSED = "connectionClosedEvent"
READY = "connectionReadyEvent"


def control(refresh, app=None):
    commands = ["hello", "isMaster", "saslContinue"] if refresh else ["saslContinue"]
    data = {"failCommands": commands, "blockConnection": True, "blockTimeMS": 15}
    if app:
        data.update(appName=app)
    return {"configureFailPoint": "failCommand", "data": data,
            "mode": "alwaysOn" if refresh else {"times": 1}}


def program(index, name, command, request, key, expected):
    request = {"defaults": OPTIONS, "off": server_faults.OFF, **request}
    step = pool_events.Check(command, request, (key,), {"enabled": True, "disabled": True, **expected})
    return pool_events.Program("auth_timeout_" + name, (step,), auth_monitor.PROFILE, SUITE, index)


def background(refresh):
    app = "refreshTimeoutBackgroundPoolTest" if refresh else "timeoutBackgroundPoolTest"
    req = {"options": {"minPoolSize": 1, "timeoutMS": 20 if refresh else 10, "appname": app},
           "control": control(refresh, app), "waitMS": 10000, "event": READY if refresh else CLOSED}
    expected = {"events": [CREATED, req["event"]], "faults": Kind.POSITIVE if refresh else 1}
    return program(int(refresh), "refresh" if refresh else "background", "hello", req,
                   REFRESH if refresh else POOL, expected)


def selection(short):
    options = {"timeoutMS": 10 if short else 20, "serverSelectionTimeoutMS": 20 if short else 10}
    req = {"options": options, "control": control(False), "database": "db", "collection": "coll",
           "document": {"x": 1}}
    expected = {"timeout": True, "elapsedUS": Distance(1, 15000), "faults": 1}
    return program(2 + int(short), "operation" if short else "selection", "insert", req, CHECKOUT, expected)


def histories():
    return [background(False), background(True), selection(False), selection(True)]
