"""Prove installation for logging examples without deploying their private input scripts."""

from . import api_peer, private_logs, server_faults
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Ref, require


RULE = "client.fault_log_control"
SUITE = private_logs.SUITE
CASES = {1: "authenticate", 3: "saslStart", 5: "saslContinue", 9: "createUser", 11: "updateUser"}


def compile_program(index):
    require(type(index) is int and index in CASES, "published closure example")
    command = CASES[index]
    target = {"failCommands": [command], "closeConnection": True}
    if command not in ("createUser", "updateUser"):
        target["appName"] = private_logs.APPLICATION
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": target}
    # Only the filter is under test here. No valid account name, credentials,
    # mechanism, roles or conversation data can reach a deployment.
    req = {"api": api_peer.API, "database": private_logs.DATABASE, "command": {command: 1},
           "observeAttempts": True, "observeAttemptErrors": True}
    events = [{"name": command, "database": private_logs.DATABASE, "command": {}}]
    attempts = [{"phase": "started", "commandName": command, "requestId": Bind("probe", Kind.INT64)},
                Contains({"phase": "failed", "commandName": command, "requestId": Ref("probe", Kind.INT64),
                          "streamSocket": True})]
    failure = Contains({"domain": "other", "code": Kind.POSITIVE, "message": Kind.NONEMPTY})
    expect = Contains({"success": False, "events": events, "attemptEvents": attempts, "error": failure})
    call = Call((RULE,), command, req, expect)
    plan = ClientHistory("log_redaction_" + str(index), (call,))
    return server_faults.with_control(plan, SUITE, index, 0, point, 0, 1, 1, shared=False, owner="failPointClient")


def histories():
    return [compile_program(index) for index in CASES]
