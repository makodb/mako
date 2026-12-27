"""Admission and immutable settings on one private libmongoc client pool."""

from dataclasses import dataclass

from . import client_metadata, selection_logs, stable_client
from .client import Call, ClientHistory
from .terms import Contains, Kind, ok, require


SUITE = "pool-settings"
BORROW = "client.pool_borrow"
CAPACITY = "client.pool_capacity"
API = "client.pool_api"
APP = "client.pool_appname"
WRAPPER = "client.pool_wrapper"
local = selection_logs.local


@dataclass(frozen=True)
class PoolHistory(ClientHistory):
    pass


class Pool:
    def __init__(self):
        self.steps = [local("new", BORROW), local("set_apm_callbacks", BORROW),
                      local("set_apm_callbacks", BORROW, {"success": False})]
        self.borrowers = set()
        self.limit = None
        self.started = False
        self.api = None

    def maximum(self, size):
        require(type(size) is int and 1 <= size <= 3 and (not self.limit or self.limit < size),
                "positive growing pool bound")
        self.limit = size
        self.steps.append(local("max_size", CAPACITY, size=size))

    def take(self, slot):
        require(type(slot) is int and 1 <= slot <= 4 and slot not in self.borrowers and self.limit,
                "unused borrower slot after capacity is set")
        room = len(self.borrowers) < self.limit
        if room:
            self.started = True
            self.borrowers.add(slot)
        self.steps.append(local("try_pop", BORROW, {"success": room}, poolSlot=slot))

    def release(self, slot):
        require(type(slot) is int and slot in self.borrowers, "return one live client")
        self.borrowers.remove(slot)
        self.steps.append(local("push", BORROW, poolSlot=slot))

    def declare(self, config):
        stable_client.api_fields(config)
        require(config is not None, "versioned server API required")
        repeated = self.api is not None
        rejected = repeated or self.started
        request = {"api": selection_logs.POOL + "set_server_api", "serverApi": dict(config)}
        fields = {"events": [], "logs": [], "success": not rejected}
        if rejected:
            fields["error"] = Contains({"alreadySet": repeated, "tooLate": not repeated,
                                        "message": Kind.NONEMPTY})
        else:
            self.api = dict(config)
        self.steps.append(Call((API,), None, request, Contains(fields, () if rejected else ("error",))))

    def ping(self):
        require(1 in self.borrowers, "application borrower")
        request = {"api": "mongoc_client_command_simple", "database": "admin", "command": {"ping": 1}}
        started = {"name": "ping", "database": "admin", "operationId": Kind.INT64, "command": Contains({"ping": 1})}
        expected = Contains({"success": True, "reply": ok(), "events": [started], "logs": []}, ("error",))
        call = Call(("client.monitor", "client.pool_inherit"), "ping", request, expected)
        self.steps.append(stable_client.annotate(call, self.api))

    def finish(self, name):
        require(not self.borrowers, "all borrowers returned before destroy")
        return PoolHistory("driver-pool_" + name, (*self.steps, local("destroy", BORROW)))


def capacity(start, end):
    require(type(start) is type(end) is int and 1 <= start <= end <= 3, "bounded checkouts")
    p = Pool()
    p.maximum(start)
    for slot in range(1, start + 2):
        p.take(slot)
    if start < end:
        p.maximum(end)
        for slot in range(start + 1, end + 2):
            p.take(slot)
    p.ping()
    p.release(1)
    p.take(1)
    p.ping()
    p.take(end + 1)
    for slot in range(end, 0, -1):
        p.release(slot)
    return p.finish(f"capacity_{start}_{end}")


def declaration(name, config):
    p = Pool()
    p.maximum(1)
    if config is not None:
        p.declare(config)
        p.declare({"version": "1", "strict": False})
    p.take(1)
    p.declare({"version": "1", "deprecationErrors": True})
    p.ping()
    p.release(1)
    p.declare({"version": "1", "strict": True})
    p.take(1)
    p.ping()
    p.release(1)
    return p.finish("api_" + name)


def metadata(*, borrow):
    require(type(borrow) is bool, "pool metadata phase")
    p = Pool()
    p.maximum(1)
    assigned = False
    for name in ("é" * 64 + "a", "é" * 64, "replaced"):
        valid = not assigned and len(name.encode()) <= 128
        p.steps.append(local("set_appname", APP, {"success": valid}, appName=name))
        assigned |= valid
    for info in (("", None, None), ("bad / name", None, None), ("a", "a / b", None),
                 ("b", None, "a / b"), client_metadata.WRAPPER, ("library", None, None)):
        p.steps.append(local("append_metadata", WRAPPER, {"success": client_metadata.accepted(info)},
                             **client_metadata.arguments(info)))
    if borrow:
        p.take(1)
        for api, rule, args in ((client_metadata.APPEND, WRAPPER, {"name": "borrower"}),
                                (client_metadata.SET_APP, APP, {"appName": "borrower"})):
            rejected = Contains({"success": False, "events": [], "logs": []}, ("error",))
            p.steps.append(Call((rule,), None, {"api": api, **args}, rejected))
        p.ping()
        p.release(1)
    return p.finish("borrowed_metadata" if borrow else "idle_metadata")


def histories():
    return [*(capacity(first, last) for first, last in ((1, 1), (2, 2), (1, 2), (2, 3), (1, 3))),
            declaration("plain", None), declaration("v1", {"version": "1"}),
            declaration("strict", {"version": "1", "strict": True}),
            declaration("false", {"version": "1", "strict": False, "deprecationErrors": False}),
            declaration("deprecation", {"version": "1", "deprecationErrors": True}),
            metadata(borrow=False), metadata(borrow=True)]
