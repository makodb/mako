"""On three healthy voters, distinguish chaining, reconfiguration and a local override."""

from dataclasses import dataclass, replace

from . import primary_catchup, replica, voters
from .terms import Bag, Bind, ConfigReplyVersion, ConfigVersion, Contains, History, Kind, Number, OneOf, Ref, ok, require


SUITE = "sync-chaining"
NAME = "voter_secondary_chaining"
DISABLED = "voter_chaining_disabled"
OVERRIDE = "enableOverrideClusterChainingSetting"
COLL = "chain"
VERSION = Ref("chainVersion", Kind.POSITIVE)
REVISED = ConfigVersion(VERSION, 1)
MEMBERS = tuple({"_id": i, "host": host} for i, host in enumerate(voters.HOSTS))
ROWS = tuple({"_id": i} for i in range(1, 7))


@dataclass(frozen=True)
class Controlled(voters.MemberStep):
    before: tuple[primary_catchup.Fixture, ...] = ()


def controlled(step, *controls):
    return Controlled(**{**vars(step), "member_event": "chaining"}, before=controls)


def admin(role, rule, command, expect):
    return voters.MemberStep((*voters.WIRE, rule), {**command, "$db": "admin"}, expect, via=role)


def config(*, initial=False):
    version = Bind(VERSION.name, VERSION.kind) if initial else REVISED
    members = Bag([Contains({**m, "votes": 1}) for m in MEMBERS])
    expected = Contains({"_id": voters.NAME, "members": members, "version": ConfigReplyVersion(version),
                         "settings": Contains({"chainingAllowed": initial})})
    request = {"replSetGetConfig": 1, "commitmentStatus": True}
    return admin("primary", "chain.config", request, ok(config=expected, commitmentStatus=True))


def disable():
    revised = {"_id": voters.NAME, "members": list(MEMBERS), "version": REVISED,
               "settings": {"chainingAllowed": False}}
    return admin("primary", "chain.disable",
                 {"replSetReconfig": revised, "maxTimeMS": 30000, "force": False}, ok())


def topology():
    for role in voters.ROLES:
        greeting = voters.hello(role)

        def advertised(version):
            return replace(greeting.expect, fields={**greeting.expect.fields, "setVersion": version})

        yield replace(greeting, rules=(*greeting.rules, "chain.advertise"), expect=advertised(REVISED),
                      pending=advertised(ConfigVersion(VERSION)))


def parameter(role, enabled):
    return admin(role, "chain.override", {"getParameter": 1, OVERRIDE: 1}, ok(**{OVERRIDE: enabled}))


def select(role, target, rule):
    require(role in ("left", "right") and target in voters.ROLES and role != target, "other upstream")
    return admin(role, rule, {"replSetSyncFrom": voters.MEMBERS[target]}, ok())


def source(role, target, *, wait=True):
    require(role in ("left", "right") and target in voters.ROLES and role != target, "other upstream")
    result = voters.source_status(role, target)
    poll = voters.status(role)
    previous = [voters.source_status(role, k) for k in (*voters.ROLES, None) if k not in (role, target)]
    return replace(poll, rules=(*poll.rules, "chain.source"), expect=result,
                   pending=OneOf(tuple(previous)) if wait else None)


def read(role, count, *, catchup=False):
    before = list(ROWS[:count - 1]) if catchup else None
    return voters.read(role, list(ROWS[:count]), before, collection=COLL)


def write(count):
    return voters.write([ROWS[count - 1]], collection=COLL)


def from_secondary(role, upstream, count):
    # The two writes use different paused nodes, each for the first time.
    # The selected source must actually be ahead when the command is sent.
    request = {"insert": COLL, "documents": [ROWS[count - 1]],
               "writeConcern": {"w": 2, "wtimeout": 15000}, "$db": voters.DB}
    marker = voters.MemberStep((*voters.WIRE, "chain.ahead"), request, ok(n=Number(1, True)))
    yield controlled(marker, *primary_catchup.pause(role))
    yield read(upstream, count, catchup=True)
    yield read(role, count - 1)
    yield select(role, upstream, "chain.secondary")
    yield controlled(source(role, upstream), primary_catchup.resume(role))
    yield read(role, count, catchup=True)


def baseline():
    yield write(1)
    for role in voters.ROLES[1:]:
        yield read(role, 1, catchup=True)
    yield config(initial=True)
    for role in voters.ROLES:
        yield parameter(role, False)
    yield select("right", "primary", "voter.sync_primary")
    yield source("right", "primary")
    yield from from_secondary("left", "right", 2)

    yield disable()
    yield write(3)
    yield config()
    yield from topology()
    for role in voters.ROLES[1:]:
        yield source(role, "primary")
        yield read(role, 3, catchup=True)


def advance():
    yield write(4)
    yield read("left", 4, catchup=True)


def disabled():
    # Keep the manual's no-change postcondition even when the requested
    # secondary was selected. No subsequent override depends on it.
    poll = source("left", "primary", wait=False)
    poll = replace(poll, rules=(*poll.rules, "chain.ignored"))
    # Keep the first status independent of subsequent source reevaluation.
    final = source("left", "primary")
    final = replace(final, rules=(*final.rules, "chain.recheck"))
    return History(DISABLED, (*baseline(), select("left", "right", "chain.ignored"), *advance(), poll,
                              config(), parameter("left", False), write(5), read("left", 5, catchup=True),
                              final), replica.VOTERS)


def operations():
    yield from baseline()
    yield from advance()
    yield read("right", 4, catchup=True)

    yield admin("right", "chain.override", {"setParameter": 1, OVERRIDE: True}, ok())
    for role in voters.ROLES:
        yield parameter(role, role == "right")
    yield config()
    yield from from_secondary("right", "left", 5)
    yield write(6)
    for role in voters.ROLES:
        yield read(role, 6, catchup=role != "primary")
    yield admin("right", "chain.override", {"setParameter": 1, OVERRIDE: False}, ok())
    yield parameter("right", False)
    yield config()


def history():
    return History(NAME, tuple(operations()), replica.VOTERS)


def histories():
    return [history(), disabled()]
