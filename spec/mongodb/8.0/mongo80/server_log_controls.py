"""Prove installation for logging examples without deploying their private input scripts."""

from . import api_peer, private_logs, server_faults
from .client import Call, ClientHistory
from .terms import Bind, Contains, FreshPassword, Kind, Ref, require


RULE = "client.fault_log_control"
SUITE = private_logs.SUITE
CASES = {1: "authenticate", 3: "saslStart", 5: "saslContinue", 9: "createUser", 11: "updateUser"}


def probe(command):
    """Use only the test document shapes, with no reusable identity or session."""
    require(command in CASES.values(), "unknown filter probe")
    if command == "authenticate":
        return {command: 1, "mechanism": "MONGODB-X509", "user": "CN=contract"}
    if command in ("saslStart", "saslContinue"):
        marker = "aW5lcnQ="  # base64 of "inert"
        if command == "saslStart":
            return {command: 1, "payload": marker, "mechanism": "MONGODB-X509"}
        return {command: 1, "conversationId": 0, "payload": marker}
    return {command: "filter_probe", "pwd": FreshPassword(), "roles": []}


def compile_program(index):
    require(type(index) is int and index in CASES, "published closure example")
    command = CASES[index]
    target = {"failCommands": [command], "closeConnection": True}
    if command not in ("createUser", "updateUser"):
        target["appName"] = private_logs.APPLICATION
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": target}
    req = {"api": api_peer.API, "database": private_logs.DATABASE, "command": probe(command),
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
