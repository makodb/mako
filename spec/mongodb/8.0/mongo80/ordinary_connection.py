"""Explicit loadBalanced URI options against ordinary standalone and routed servers."""

from dataclasses import dataclass

from . import replica, stable_client
from .client import Call, ClientHistory
from .terms import Contains, Elements, History, Number, Step, TextIncludes, ok, require


SUITE = "load_balancers/non-lb-connection-establishment"
REJECT = "client.balance_required"
ACCEPT = "client.balance_disabled"
REASON = "Driver attempted to initialize in load balancing mode, but the server does not support this mode"
DATABASES = {True: "lbTrueDb", False: "lbFalseDb"}


@dataclass(frozen=True)
class Connection(ClientHistory):
    load_balanced: bool = False


def history(enabled, profile):
    require(type(enabled) is bool and profile in ("standalone", replica.ROUTER), "ordinary endpoint")
    db = DATABASES[enabled]
    command = {"ping": 1}
    request = {"api": "mongoc_database_command_simple", "database": db, "command": command,
               "observeBalance": True}
    if enabled:
        greeting = Contains({"opcode": 2013, "name": "hello", "namespace": "admin", "loadBalanced": True})
        error = Contains({"invalidLoadBalancer": True, "message": TextIncludes((REASON,))})
        result = Contains({"events": [], "success": False, "error": error,
                           "greetings": [greeting], "pings": []})
        step = Call((REJECT,), None, request, result)
    else:
        greeting = Contains({"opcode": 2004, "name": "isMaster", "namespace": "admin.$cmd"}, ("loadBalanced",))
        event = {"name": "ping", "database": db, "command": Contains(command)}
        result = Contains({"events": [event], "success": True, "reply": ok(),
                           "greetings": Elements(greeting, minimum=1), "pings": [{"name": "ping", "codec": None}]},
                          ("error",))
        call = Call(("client.monitor", ACCEPT), "ping", request, result)
        step = stable_client.annotate(call, None)
    name = "driver-load-balanced-" + str(enabled).lower() + "-" + profile
    return Connection(name, (step,), profile, load_balanced=enabled)


def histories():
    return [history(enabled, profile) for profile in ("standalone", replica.ROUTER) for enabled in (True, False)]


def probes():
    """An ordinary endpoint can answer hello without claiming a service identity."""
    for profile in ("standalone", replica.ROUTER):
        router = profile == replica.ROUTER
        fields = {"msg": "isdbgrid"} if router else {}
        expected = ok(isWritablePrimary=True, maxWireVersion=Number(25, True), **fields)
        expected = Contains(expected.fields, (*expected.absent, "serviceId"))
        request = {"hello": 1, "loadBalanced": True, "$db": "admin"}
        rules = ("wire.body", "wire.frame", "wire.balance_probe", "route.hello" if router else "server.hello")
        yield History("hello_balance_probe_" + profile, (Step(rules, request, expected),), profile)
