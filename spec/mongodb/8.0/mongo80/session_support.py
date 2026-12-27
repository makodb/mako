"""Session support in the handshake, with an unchanged control."""

from dataclasses import replace

from . import stable_client
from .client import Call, Client, ComparedCall
from .session_client import SessionClient
from .terms import Contains, Kind, TextIncludes, ok, require, same_pattern


SUITE = "session-support"
PREFIX = "driver-session_support_"
TIMEOUT = "logicalSessionTimeoutMinutes"
MODES = ("present", "absent", "null")
PROBE = "client.session_support_hello"
IMPLICIT = "client.session_support_implicit"
PUBLIC = "client.session_support_start"
RELEASE = "client.session_support_release"


def hello(mode):
    reply = ok(isWritablePrimary=True, maxWireVersion=25)
    if mode == "absent":
        reply = replace(reply, absent=(*reply.absent, TIMEOUT))
    else:
        reply = replace(reply, fields={**reply.fields, TIMEOUT: 30 if mode == "present" else None})
    request = {"api": "mongoc_client_command_simple", "database": "admin", "command": {"hello": 1}}
    event = {"name": "hello", "database": "admin", "command": Contains({"hello": 1})}
    return Call((PROBE, "client.monitor"), "hello", request,
                Contains({"success": True, "reply": reply, "events": [event]}, ("error",)))


def explicit(collection):
    # Only a returned handle enables the two subsequent operations. An
    # immediate failure receives no credit for either operation.
    issue = Contains({"message": TextIncludes(("session",))})
    failure = Contains({"success": False, "error": issue})
    request = {"api": "mongoc_client_start_session", "probeUnsupported": True, "collection": collection}
    primary = Call((PUBLIC,), None, request, Contains({"events": [], "success": True,
                                                    "read": failure, "write": failure}, ("error",)))
    rejected = Contains({"sessionFailure": True, "message": TextIncludes(("Server does not support sessions",))})
    release = Contains({"events": [], "success": False, "error": rejected}, ("read", "write"))
    return ComparedCall.alongside(primary, RELEASE, release)


def history(mode):
    require(mode in MODES, "session handshake condition")
    c = SessionClient("session_support_" + mode)
    c.calls.append(hello(mode))
    if mode == "present":
        c.find({}, limit=1)
        c.insert([{"_id": 1}])
        c.start()
        c.find({"_id": 1}, limit=1)
        c.insert([{"_id": 2}])
        c.end()
    else:
        plain = Client(c.name)
        plain.find({}, limit=1)
        plain.insert([{"_id": 1}])
        plain.find({"_id": 1}, limit=1)
        for call in plain.calls:
            event, = call.expect.fields["events"]
            body = event["command"]
            cmd = replace(body, absent=(*body.absent, "lsid", "txnNumber"))
            expect = replace(call.expect, fields={**call.expect.fields, "events": [{**event, "command": cmd}]})
            c.calls.append(replace(call, rules=(*call.rules, IMPLICIT), expect=expect))
        c.calls.append(explicit(c.collection))
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for mode in MODES:
        yield history(mode)


def condition(plan):
    mode = plan.name.removeprefix(PREFIX)
    require(mode in MODES and same_pattern(history(mode), plan), "invalid session support schedule")
    return mode
