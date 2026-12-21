"""Three equal-priority voting data nodes. Election winners are unconstrained."""

from dataclasses import dataclass, replace

from . import replica
from .client import Client
from .placement import cursor
from .terms import Bag, Contains, History, Kind, Number, Ref, Step, Violation, check, fail, ok, require


HOSTS = tuple(Ref("host" + str(i), Kind.STRING) for i in range(3))
ROLES = ("primary", "left", "right")
MEMBERS = {name: Ref(name, Kind.STRING) for name in ROLES}
NAME = replica.SET_NAME
DB = "voting"
COLL = "events"
WIRE = ("wire.frame", "wire.body")


@dataclass(frozen=True)
class MemberStep(Step):
    via: str = "primary"


def assignment(samples):
    """Return member indices by role after convergence, or None while electing."""
    require(len(samples) == 3, "one discovery observation per configured voter")
    leaders, followers = [], []
    for i, response in enumerate(samples):
        check(ok(), response, {})
        if type(response.get("isWritablePrimary")) is not bool:
            raise Violation("a voter must report its writability")
        if "setName" in response and response["setName"] != NAME:
            raise Violation("unexpected replica set in election")
        secondary = response.get("secondary", False)
        if type(secondary) is not bool or secondary and response["isWritablePrimary"]:
            raise Violation("inconsistent member role")
        if response["isWritablePrimary"]:
            leaders.append(i)
        elif secondary:
            followers.append(i)
    if len(leaders) > 1:
        raise Violation("multiple writable voters during a stable election")
    if len(leaders) != 1 or len(followers) != 2:
        return None
    # A newly elected primary can precede the heartbeat advertising its
    # address. Require the advertised address on the final snapshot.
    if any("primary" not in response for response in samples):
        return None
    return dict(zip(ROLES, leaders + followers))


def bindings(addresses, roles=None):
    require(len(addresses) == len(set(addresses)) == 3 and all(type(v) is str and v for v in addresses),
            "three distinct voter endpoints")
    env = {ref.name: address for ref, address in zip(HOSTS, addresses)}
    if roles is not None:
        require(set(roles) == set(ROLES) and all(type(i) is int for i in roles.values())
                and set(roles.values()) == {0, 1, 2}, "one role per voter")
        env.update({role: addresses[i] for role, i in roles.items()})
    return env


def hello(role):
    primary = role == "primary"
    return MemberStep((*WIRE, "voter.roles"), {"hello": 1, "$db": "admin"},
                      ok(setName=NAME, isWritablePrimary=primary, secondary=not primary,
                         me=MEMBERS[role], primary=MEMBERS["primary"], hosts=Bag(list(HOSTS))), via=role)


def status(role):
    primary = role == "primary"
    state = 1 if primary else 2
    rows = []
    for name, address in MEMBERS.items():
        if name == role:
            rows.append(Contains({"name": address, "self": True, "state": state,
                                  "stateStr": "PRIMARY" if primary else "SECONDARY"}))
        else:
            # A peer's last heartbeat may lag its current state.
            rows.append(Contains({"name": address}, ("self",)))
    return MemberStep((*WIRE, "voter.status"), {"replSetGetStatus": 1, "$db": "admin"},
                      ok(set=NAME, myState=state, members=Bag(rows)), via=role)


def bootstrap():
    config = {"_id": NAME, "members": [{"_id": i, "host": h} for i, h in enumerate(HOSTS)]}
    request = {"replSetInitiate": config, "$db": "admin"}
    first = MemberStep((*WIRE, "voter.initiate"), request, ok(), via="initiator")
    members = Bag([Contains({**m, "votes": 1}) for m in config["members"]])
    inventory = MemberStep((*WIRE, "voter.config"), {"replSetGetConfig": 1, "$db": "admin"},
                           ok(config=Contains({"_id": NAME, "members": members})))
    return History(replica.VOTER_INIT, (first, *(hello(r) for r in ROLES), inventory,
                                      *(status(r) for r in ROLES)), replica.VOTERS)


def write(rows, w=3):
    cmd = {"insert": COLL, "documents": rows, "writeConcern": {"w": w, "wtimeout": 8000}, "$db": DB}
    return MemberStep((*WIRE, "voter.all"), cmd, ok(n=Number(len(rows), True)))


def read(role, rows, previous=None):
    command = {"find": COLL, "filter": {}, "sort": {"_id": 1}}
    if role != "primary":
        command["$readPreference"] = {"mode": "secondary"}
    ns = DB + "." + COLL
    return MemberStep((*WIRE, "voter.visible"), {**command, "$db": DB}, cursor(rows, ns),
                      pending=cursor(previous, ns) if previous is not None else None, via=role)


def replicated():
    rows = [{"_id": 1, "message": "three"}]
    steps = [write(rows), read("primary", rows)]
    for role in ROLES[1:]:
        steps.append(read(role, rows, []))
        cmd = {"insert": COLL, "documents": [{"_id": len(steps), "message": "forbidden"}], "$db": DB}
        steps.append(MemberStep((*WIRE, "voter.secondary"), cmd, fail(), via=role))
    steps.extend(read(r, rows) for r in ROLES)
    return History("voter_writes", tuple(steps), replica.VOTERS)


def client():
    c = Client("voter_discovery")
    c.insert([{"_id": 1, "n": 3}])
    c.update({"_id": 1}, {"$inc": {"n": 2}})
    c.find({}, sort={"_id": 1})
    calls = tuple(replace(call, rules=(*call.rules, "client.voters")) for call in c.calls)
    return replace(c.finish(), steps=calls, profile=replica.VOTERS)
