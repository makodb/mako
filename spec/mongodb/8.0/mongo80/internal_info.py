"""Published self-managed diagnostics, including a held backup lock."""

from dataclasses import replace

from . import replica, routing
from .client import simple_commands
from .locks import Barrier, admin
from .terms import Contains, Elements, History, IfPresent, Kind, SourceReview, fail, ok


def report(held=False, *, example=False):
    conversion = Kind.CONVERSION if example else IfPresent(Kind.CONVERSION)
    detail = {"convertMode": conversion, "enqueueAtFront": Kind.BOOLEAN,
              "compatibleFirst": Kind.BOOLEAN, "debugInfo": Kind.STRING, "clientInfo": Kind.DOCUMENT}
    lock = Contains({"mode": Kind.LOCK_MODE, **detail})
    queue = Elements(lock)
    resource = Contains({"resourceId": Kind.NONEMPTY, "granted": queue, "pending": queue})
    witness = Contains({"granted": Elements(Kind.DOCUMENT, minimum=1)}) if held else None
    return ok(lockInfo=Elements(resource, some=witness))


def client_info():
    return replace(ok(), payload_beyond=("ok", "operationTime", "$clusterTime", "code", "codeName", "errmsg"))


def locks(held=False):
    step = admin("locks.queues", {"lockInfo": 1}, report(held))
    rules = (*step.rules, "locks.held") if held else step.rules
    return replace(step, rules=rules, review=SourceReview("locks.report", report(held, example=True)))


def diagnostic():
    return (locks(),
            admin("internal.client", {"whatsmyuri": 1}, client_info()))


def histories():
    yield History("internal_diagnostics", diagnostic())
    b = Barrier("internal_info")
    b.acquire()
    b.model.steps.append(locks(held=True))
    b.release()
    b.model.steps.append(locks())
    yield b.finish()
    hello = routing.hello()
    routed = routing.admin("locks.parity", {"lockInfo": 1}, report())
    yield History("internal_router", (hello, replace(routed, review=SourceReview("locks.router", fail())), hello),
                  replica.ROUTER)


def client():
    commands = tuple(replace(step, review=None) for step in diagnostic())
    return simple_commands("internal_info", "client.internal_info", commands)
