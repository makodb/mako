"""A process exit is distinct from a successful command envelope."""

from dataclasses import replace

from .client import ClientHistory
from .locks import admin
from .model import Model
from .secure import Access
from .terms import History, ProcessExit, Step, Violation, check, fail, ok, require

PROFILE = "private-shutdown"


def terminate(force=None):
    require(force is None or type(force) is bool, "force must be Boolean")
    request = {"shutdown": 1}
    rules = ("wire.body", "stop.clean")
    if force is not None:
        request.update(force=force, timeoutSecs=1, comment={"reason": "isolated shutdown"})
        rules += ("stop.options",)
    return Step(rules, {**request, "$db": "admin"}, ProcessExit(0, ok()))


def verify(step, reply, closed, status):
    expected = step.expect
    if (type(expected) is not ProcessExit or type(status) is not int
            or status != expected.status or closed is not True):
        raise Violation("expected closed connection and clean process exit")
    if reply is not None:
        check(expected.optional_reply, reply, {})


def histories():
    wrong = admin("stop.admin", {"shutdown": 1}, fail())
    wrong = replace(wrong, request={**wrong.request, "$db": "application"})
    live = admin("server.ping", {"ping": 1}, ok())
    return (History("shutdown_database", (wrong, live), PROFILE),
            History("shutdown_default", (live, terminate()), PROFILE),
            History("shutdown_force", (live, terminate(True)), PROFILE))


def recovery():
    model = Model("shutdown_reopen", "reports", "lifecycle")
    model.issue({"insert": "reports", "documents": [{"_id": 47, "state": "acknowledged"}],
                 "writeConcern": {"w": 1}})
    model.issue({"find": "reports", "filter": {}})
    write, read = model.finish().steps
    read = replace(read, rules=(*read.rules, "stop.persist"), reopen_before=True)
    return History(model.name, (write, terminate(False), read), PROFILE)


def denied():
    user = Access()
    user.bootstrap()
    identity = user.calls[-1]
    user.send("client.stop_denied", "admin", {"shutdown": 1}, fail(13), allowed=False)
    user.record(identity)
    return ClientHistory("driver-shutdown_denied", tuple(user.calls), profile="secure")
