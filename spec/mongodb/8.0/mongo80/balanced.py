"""Load balanced initial handshakes and driver service identifiers."""

from dataclasses import dataclass, replace

from . import api_peer, apm, ordinary_connection, replica, routing
from .terms import Bind, Contains, History, Kind, Number, Ref, Step, ok

SUITE = "balanced-endpoints"
PROFILE = replica.BALANCED
INIT = replica.SETUPS[PROFILE]
FIRST = Ref("firstService", Kind.OBJECT_ID)
SECOND = Ref("secondService", Kind.OBJECT_ID)


@dataclass(frozen=True)
class Socket(Step):
    """Named independent socket to one of two loopback listeners."""
    via: str = "single"
    slot: int = 0


def bootstrap():
    return replace(routing.bootstrap(), name=INIT, profile=PROFILE)


def greeting(slot, identity, *, via="multiple", declared=True):
    req = {"hello": 1, "$db": "admin"}
    if declared:
        req["loadBalanced"] = True
    normal = routing.hello().expect
    if identity is None:
        expected = replace(normal, absent=(*normal.absent, "serviceId"))
    else:
        expected = Contains({**normal.fields, "serviceId": identity}, normal.absent)
    return Socket((*routing.WIRE, "balance.first" if identity else "balance.later"),
                  req, expected, via=via, slot=slot)


def count(n):
    return routing.admin("balance.count", {"serverStatus": 1},
                         ok(connections=Contains({"loadBalanced": Number(n, True)})))


def connections():
    # The application listener distributes new TCP connections round
    # robin. Two services never share an ObjectId. Existing sockets stay put.
    primary = Bind(FIRST.name, FIRST.kind, fresh=True)
    secondary = Bind(SECOND.name, SECOND.kind, fresh=True)
    return History("balance_connections", (
        count(0), greeting(0, primary), greeting(0, None), count(1),
        greeting(1, secondary), greeting(1, None, declared=False), count(1),
        greeting(2, FIRST), count(2), greeting(3, SECOND),
        greeting(4, FIRST, via="single"), count(3),
    ), PROFILE)


def missing():
    return History("balance_undeclared", (greeting(0, None, via="single", declared=False),), PROFILE)


def wire_cases():
    from . import balanced_disconnect
    return [bootstrap(), connections(), missing(), *balanced_disconnect.histories()]


def client():
    # Bind the ID in the actual handshake before observing the explicit
    # hello, ping and their public callbacks on the selected connection.
    steps = apm.start()
    steps.append(apm.observe(api_peer.command({"ping": 1}, None, ("client.api_ping", "client.api_omitted")), 1, ok()))
    service = Ref("handshakeService", Kind.OBJECT_ID)
    for pos in (-2, -1):
        step = steps[pos]
        for event in step.expect.fields["callbacks"]:
            key = "mongoc_apm_command_" + event["phase"] + "_get_service_id"
            event["calls"][key] = service
        fields = step.expect.fields
        if pos == -2:
            greeting = Contains({"opcode": 2013, "name": "hello", "namespace": "admin", "loadBalanced": True,
                                 "serviceId": Bind(service.name, service.kind)})
            response = fields["reply"]
            response = replace(response, absent=(*response.absent, "serviceId"))
            fields = {"greetings": [greeting], **fields, "reply": response}
        else:
            fields = {**fields, "pings": [{"name": "ping", "codec": None}]}
        rules = tuple(r for r in step.rules if r != "client.apm_connection")
        steps[pos] = replace(step, rules=(*rules, "client.balance_service"), expect=replace(step.expect, fields=fields))
    return ordinary_connection.Connection("driver-balanced-service", tuple(steps), PROFILE, load_balanced=True)
