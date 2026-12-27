"""Isolate server authentication counters before a pooled application command."""

from . import heartbeat_modes, replica, scram_prose as scram, topology_events
from .client import Call, ClientHistory
from .driver_helpers import Program
from .terms import Contains, Kind, Number, ok, require, same_pattern


SUITE = "monitor-auth"
PREFIX = "driver-auth-check-"
OPEN = "client.auth_monitor_only"
APPLICATION = "client.auth_pool_socket"
CASES = (("new", None), ("both", None), ("new", scram.SHA256), ("one", scram.SHA1))
MONITORED = [{heartbeat_modes.START: False}, {heartbeat_modes.SUCCESS: False}] * 2


def counters(mechanism=None, *, negotiate=False):
    return {"discovery": int(negotiate),
            "speculative": {m: int(m == mechanism) for m in scram.MECHANISMS},
            "attempts": {m: int(m == mechanism) for m in scram.MECHANISMS},
            "authenticated": {m: int(m == mechanism) for m in scram.MECHANISMS}}


def client(index):
    require(type(index) is int and index in range(len(CASES)), "pooled monitoring case")
    control = topology_events.control
    command = {"dbStats": 1}
    request = {"api": "mongoc_database_command_simple", "database": scram.DATABASE, "command": command}
    started = {"name": "dbStats", "database": scram.DATABASE, "command": Contains(command),
               "operationId": Kind.INT64}
    result = Contains({"success": True, "events": [started], "logs": [],
                       "reply": ok(db=scram.DATABASE, collections=Number(1, True), objects=Number(1, True))},
                      ("error",))
    calls = (control("new_with_error", OPEN, monitorAccount=True),
             control("set_error_api", OPEN), control("set_apm_callbacks", OPEN, observeHeartbeats=True),
             control("pop", OPEN, deferWait=True),
             control("push", OPEN, {"discovery": MONITORED}, waitFor="succeeded", count=2, prefix=4),
             control("pop", APPLICATION, deferWait=True), Call((APPLICATION,), "dbStats", request, result),
             control("push", APPLICATION, {"discovery": MONITORED}, waitFor="succeeded", count=3, prefix=4),
             control("destroy", APPLICATION))
    return ClientHistory(PREFIX + str(index), calls, replica.AUTH_SINGLE)


def pooled(plan):
    return plan.name.startswith(PREFIX) and any(same_pattern(plan, client(i)) for i in range(len(CASES)))


def history(index):
    schedule = client(index)
    name, mechanism = CASES[index]
    request = {"account": name, "explicit": mechanism, "poolSize": 1, "heartbeatMS": 500,
               "calls": [step.request for step in schedule.steps]}
    expected = {"calls": [step.expect for step in schedule.steps], "beforeOperation": counters(),
                "operation": counters(mechanism or scram.SHA256, negotiate=mechanism is None),
                "afterOperation": counters()}
    step = Call((OPEN, APPLICATION), "dbStats", request, expected)
    return Program("auth_background_" + str(index), (step,), replica.AUTH_SINGLE, SUITE, index)


def histories():
    return [history(i) for i in range(len(CASES))]


def registered(plan):
    return type(plan) is Program and any(same_pattern(plan, ref) for ref in histories())
