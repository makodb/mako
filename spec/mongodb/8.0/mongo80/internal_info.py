"""Published self-managed diagnostics, including a held backup lock."""

from dataclasses import dataclass, replace

from . import replica, routing
from .client import simple_commands
from .locks import Barrier, admin
from .terms import Contains, Elements, History, IfPresent, Kind, Ref, SourceReview, Step, fail, ok


CALLER = Ref("callingSocket", Kind.LOOPBACK_CLIENT)


@dataclass(frozen=True)
class Identify(Step):
    """The adapter supplies the sending socket's local address before the first write."""
    local_endpoint: Ref = CALLER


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
    return ok(you=Kind.LOOPBACK_CLIENT)


def identify():
    return Identify(("wire.frame", "wire.body", "internal.client"),
                    {"whatsmyuri": 1, "$db": "admin"}, ok(you=CALLER))


def locks(held=False):
    step = admin("locks.queues", {"lockInfo": 1}, report(held))
    rules = (*step.rules, "locks.held") if held else step.rules
    return replace(step, rules=rules, review=SourceReview("locks.report", report(held, example=True)))


def diagnostic():
    own = Contains({"client": CALLER, "desc": Kind.NONEMPTY, "connectionId": Kind.POSITIVE})
    lookup = admin("internal.correlate", {"currentOp": 1, "client": CALLER}, ok(inprog=[own]))
    return (locks(), identify(), lookup)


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
    commands = (replace(locks(), review=None), admin("internal.client", {"whatsmyuri": 1}, client_info()))
    return simple_commands("internal_info", "client.internal_info", commands)
