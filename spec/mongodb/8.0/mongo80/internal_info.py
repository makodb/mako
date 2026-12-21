"""Published self-managed diagnostics, including a held backup lock."""

from dataclasses import replace

from . import replica, routing
from .client import simple_commands
from .locks import Barrier, admin
from .terms import Contains, Elements, History, Kind, OneOf, fail, ok


def report(held=False):
    detail = {"convertMode": Kind.NONEMPTY, "enqueueAtFront": Kind.BOOLEAN,
              "compatibleFirst": Kind.BOOLEAN, "debugInfo": Kind.STRING, "clientInfo": Kind.DOCUMENT}
    lock = OneOf(tuple(Contains({"mode": mode, **detail}) for mode in ("S", "X", "IS", "IX")))
    queue = Elements(lock)
    resource = Contains({"resourceId": Kind.NONEMPTY, "granted": queue, "pending": queue})
    witness = Contains({"granted": Elements(Kind.DOCUMENT, minimum=1)}) if held else None
    return ok(lockInfo=Elements(resource, some=witness))


def client_info():
    return replace(ok(), payload_beyond=("ok", "operationTime", "$clusterTime", "code", "codeName", "errmsg"))


def diagnostic():
    return (admin("locks.report", {"lockInfo": 1}, report()),
            admin("internal.client", {"whatsmyuri": 1}, client_info()))


def histories():
    yield History("internal_diagnostics", diagnostic())
    b = Barrier("internal_info")
    b.acquire()
    before = admin("locks.report", {"lockInfo": 1}, report())
    b.model.steps.append(replace(before, rules=(*before.rules, "locks.held"), expect=report(True)))
    b.release()
    b.model.steps.append(before)
    yield b.finish()
    hello = routing.hello()
    denied = routing.admin("locks.router", {"lockInfo": 1}, fail())
    yield History("internal_router", (hello, denied, hello), replica.ROUTER)


def client():
    return simple_commands("internal_info", "client.internal_info", diagnostic())
