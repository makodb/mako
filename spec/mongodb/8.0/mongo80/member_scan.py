"""Discover and address members through the public, single-threaded C API."""

from dataclasses import dataclass

from . import descriptions, member_discovery as members, replica, voters
from .client import Call, ClientHistory
from .terms import Bag, Contains, Kind, Long, ok, same_pattern


PREFIX = "driver-discovery_scan_"
SEEDS = {"primary": (0,), "passive": (1,), "arbiter": (3,), "pair": (1, 3)}
TYPES = ("RSPrimary", "RSSecondary", "RSOther", "RSArbiter")
LIST = "client.member_inventory"
SCAN = "client.member_selection"
DIRECT = "client.member_direct"
QUERY = "client.member_read"


@dataclass(frozen=True)
class Scan(ClientHistory):
    endpoints: tuple = ()
    direct: bool = False


def plan(label, endpoints, direct):
    steps = []

    def add(rule, action, args=None, **result):
        body = {"api": descriptions.APIS[action], **(args or {})}
        expect = Contains({"success": True, "events": [], **result}, ("error",))
        steps.append(Call((rule,), None, body, expect))

    def inventory(indices):
        data = [{"host": members.HOSTS[i], "type": TYPES[i], "roundTrip": Kind.NONNEGATIVE} for i in indices]
        add(LIST, "list", {"sampleMembers": True}, count=len(data), members=Bag(data))
        add(LIST, "release")

    def select(i, *, secondary=False):
        rule = DIRECT if direct else SCAN
        args = {"write": False} if direct else (
            {"write": False, "preferences": "secondary"} if secondary else {"write": True})
        add(rule, "select", args)
        for key, value in (("host", members.HOSTS[i]), ("type", TYPES[i]), ("round_trip_time", Kind.NONNEGATIVE)):
            add(rule, key, {"from": "current"}, value=value)
        add(rule, "destroy", {"from": "current"})

    inventory(())
    select(endpoints[0] if direct else 0)
    inventory(endpoints if direct else (0, 1, 3))
    if not direct:
        select(1, secondary=True)
    if direct and endpoints != (3,):
        body = {"find": voters.COLL, "filter": {"_id": 1}}
        sent = {**body, "$readPreference": {"mode": "primaryPreferred"}}
        event = {"name": "find", "database": voters.DB, "command": Contains(sent)}
        request = {"api": "mongoc_client_command_simple", "database": voters.DB, "command": body}
        cursor = Contains({"ns": voters.DB + "." + voters.COLL, "id": Long(0), "firstBatch": [{"_id": 1}]})
        result = Contains({"success": True, "events": [event], "reply": ok(cursor=cursor)}, ("error",))
        steps.append(Call((QUERY, "client.monitor"), "find", request, result))
    inventory(endpoints if direct else (0, 1, 3))
    return Scan(PREFIX + label, tuple(steps), replica.VOTERS, endpoints=endpoints, direct=direct)


def histories():
    for label, indices in SEEDS.items():
        yield plan(label, indices, False)
    for i, label in enumerate(members.ROLES):
        yield plan("direct_" + label, (i,), True)


def selected(p):
    return (isinstance(p, Scan) or p.name.startswith(PREFIX) or any("sampleMembers" in s.request for s in p.steps))


def approved(p):
    return type(p) is Scan and any(p.name == other.name and same_pattern(p, other) for other in histories())


def uri(ports, p, trust):
    if (trust is not None or type(ports) is not tuple or len(ports) != len(TYPES)
            or any(type(i) is not int or not 0 < i < 65536 for i in ports)
            or len(set(ports)) != len(ports) or not approved(p)):
        raise ValueError("member scan requires the four owned endpoints")
    hosts = ",".join(f"localhost:{ports[i]}" for i in p.endpoints)
    scope = "directConnection=true" if p.direct else f"directConnection=false&replicaSet={replica.SET_NAME}"
    return (f"mongodb://{hosts}/?{scope}&retryReads=false&retryWrites=false"
            "&serverSelectionTimeoutMS=5000&socketTimeoutMS=10000")


def selection(group):
    if not group or not same_pattern(group[0], members.history()):
        return False
    known = {p.name: p for p in histories()}
    return all(same_pattern(p, known.pop(p.name, None)) for p in group[1:])
