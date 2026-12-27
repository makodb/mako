"""Distinguish an overloaded foreground scanner from an ordinary failed check."""

from . import replica, scram_prose
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "foreground-checks"
MODES = ("healthy", "overload", "retryable", "command", "closed")
APP = "contractHeartbeat"
LABEL = "SystemOverloadedError"
ID = "client.foreground_"
RETAIN = ID + "framed_reply"


def history(mode):
    require(mode in MODES, "one foreground monitor schedule")
    req = {"api": "mongoc_client_new_from_uri_with_error", "authSource": "admin",
           "authMechanism": scram_prose.SHA256, "username": "new", "database": scram_prose.DATABASE,
           "appname": APP, "heartbeatMS": 500, "holdMS": 700, "mode": mode}
    if mode != "healthy":
        data = {"appName": APP, "failCommands": ["hello", "isMaster", "ismaster"]}
        if mode == "closed":
            data["closeConnection"] = True
        else:
            labels = [] if mode == "command" else [LABEL]
            if mode == "retryable":
                labels.append("RetryableError")
            data.update(errorCode=2, errorLabels=labels)
        req["enable"] = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": data}
        req["disable"] = {"configureFailPoint": "failCommand", "mode": "off"}
    keep = mode not in ("command", "closed")
    expected = {"opened": True, "faults": int("enable" in req), "before": True, "after": True,
                "identified": True, "sameConnection": keep, "logins": 1 if keep else 2,
                "healthyAfter": True}
    if mode == "healthy":
        expected["during"] = True
    step = Check("hello", req, (ID + mode,), Contains(expected))
    if mode == "command":
        original = Call(step.rules, step.command, req, step.expect)
        alternative = Contains(dict(expected, sameConnection=True, logins=1))
        step = ComparedCall.alongside(original, RETAIN, alternative)
    return Program("foreground_" + mode, (step,), replica.AUTH_SINGLE, SUITE, 0)


def histories():
    return [history(mode) for mode in MODES]
