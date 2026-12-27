"""Unavailable auditing and unprivileged access on self-managed profiles."""

from dataclasses import replace

from . import api_strict_fields
from .client import ClientHistory
from .locks import admin
from .secure import Access, handshake
from .terms import Contains, History, Kind, Number, ok

MESSAGE = {"logApplicationMessage": "private audit check"}


def unavailable():
    # The prerequisites do not prescribe an error number. In particular,
    # an unavailable command cannot establish a specific access decision.
    return Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY})


def configuration():
    read = admin("audit.read", {"getAuditConfig": 1}, unavailable())
    update = admin("audit.write", {"setAuditConfig": 1,
                                   "filter": {"atype": {"$in": ["createCollection", "dropCollection"]}},
                                   "auditAuthorizationSuccess": False}, unavailable())
    return History("audit_disabled", (read, update, read))


def community():
    """Separate the pinned unextended Community build from the disabled case."""
    names = ("getAuditConfig", "setAuditConfig", "logApplicationMessage")
    build = admin("audit.community", {"buildInfo": 1}, ok(modules=[]))
    catalog = admin("audit.community", {"listCommands": 1},
                    ok(commands=Contains({"buildInfo": Kind.DOCUMENT, "listCommands": Kind.DOCUMENT}, names)))
    unknown = Contains({"ok": Number(0), "code": Number(59, True), "codeName": "CommandNotFound",
                        "errmsg": Kind.NONEMPTY}, ("writeErrors", "writeConcernError"))
    _, change, _ = configuration().steps
    missing = [admin("audit.missing", body, unknown)
               for body in ({"getAuditConfig": 1}, {k: v for k, v in change.request.items() if k != "$db"}, MESSAGE)]
    return History("audit_community", (build, catalog, *missing, catalog))


def community_client():
    """Pin both catalog observations and require one failed C call per missing command."""
    wire = community()
    calls = []
    for step in wire.steps:
        if "audit.missing" in step.rules:
            # Error codes in both result channels use the same int32.
            reply = replace(step.expect, fields={**step.expect.fields, "code": 59})
            step = replace(step, expect=reply)
        calls.append(step)
    return api_strict_fields.configured(replace(wire, steps=tuple(calls)), "client.audit_community", None)


def no_role():
    live, = handshake().steps
    post = admin("audit.deny", MESSAGE, unavailable())
    return History("audit_no_role", (live, post, live), "secure")


def denied():
    user = Access()
    user.bootstrap()
    before = user.calls[-1]
    user.send("client.audit_deny", "admin", dict(MESSAGE), unavailable(), allowed=False)
    user.record(before)
    return ClientHistory("driver-audit_denied", tuple(user.calls), profile="secure")
