"""Forced and automatic upstream selection across one disconnected pair of voting members."""

from dataclasses import dataclass, replace

from . import primary_catchup, replica, sync_chaining, voters
from .terms import Bag, Contains, History, Number, SourceReview, ok


SUITE = "partition-source"
NAME = "voter_partition_source"
AUTOMATIC = "voter_partition_override"
NAMES = (NAME, AUTOMATIC)
COLL = "split_source"
ROWS = tuple({"_id": n} for n in range(1, 5))
INTERVAL = 2
SAMPLES = 5
AFTER_SECONDS = 10


@dataclass(frozen=True)
class Isolated(voters.MemberStep):
    before: tuple[primary_catchup.Fixture, ...] = ()
    wait_seconds: int = 0


def control(step, action, *fixtures, delay=0):
    return Isolated(**{**vars(step), "member_event": action}, before=fixtures, wait_seconds=delay)


def configuration(*, initiate=False):
    members = [{"_id": n, "host": host, "priority": 0 if n else 2} for n, host in enumerate(voters.HOSTS)]
    config = {"_id": voters.NAME, "members": members, "settings": {"chainingAllowed": False}}
    if initiate:
        return sync_chaining.admin("initiator", "split.config", {"replSetInitiate": config}, ok())
    rows = Bag([Contains({**m, "priority": Number(m["priority"]), "votes": Number(1, True)}) for m in members])
    view = Contains({**config, "members": rows, "settings": Contains(config["settings"])})
    return sync_chaining.admin("primary", "split.config", {"replSetGetConfig": 1}, ok(config=view))


def setup():
    admin = sync_chaining.admin
    yield configuration(initiate=True)
    for n, role in enumerate(voters.ROLES):
        yield admin(role, "split.roles", {"hello": 1}, ok(
            setName=voters.NAME, primary=voters.HOSTS[0], me=voters.HOSTS[n], secondary=n != 0,
            isWritablePrimary=n == 0, hosts=[voters.HOSTS[0]], passives=Bag(list(voters.HOSTS[1:]))))
    yield configuration()
    yield admin("primary", "split.default", {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": 1},
                                            "writeConcern": {"w": "majority"}},
                ok(defaultWriteConcern=Contains({"w": Number(1, True)})))
    for role in voters.ROLES:
        yield sync_chaining.parameter(role, False)


def contact(role, connected, *, wait=True):
    """Confirm the two endpoint views, keeping the other member healthy."""
    def expect(link):
        rows = []
        for other in voters.ROLES:
            local = role == other
            reachable = link or local or other == "left"
            fields = {"name": voters.MEMBERS[other], "_id": voters.MEMBER_IDS[other],
                      "health": Number(int(reachable))}
            if local:
                fields.update(self=True, state=1 if role == "primary" else 2,
                              stateStr="PRIMARY" if role == "primary" else "SECONDARY")
            if not reachable:
                fields["state"] = 8
            rows.append(Contains(fields, () if local else ("self",)))
        return ok(set=voters.NAME, myState=1 if role == "primary" else 2, members=Bag(rows))

    step = voters.status(role)
    return replace(step, rules=(*step.rules, "split.health"), expect=expect(connected),
                   pending=expect(not connected) if wait else None)


def read(role, count, previous=None):
    return voters.read(role, list(ROWS[:count]), None if previous is None else list(ROWS[:previous]),
                       collection=COLL)


def write(n):
    if n in (1, 4):
        return voters.write([ROWS[n - 1]], collection=COLL)
    return voters.MemberStep((*voters.WIRE, "split.marker"),
                             {"insert": COLL, "documents": [ROWS[n - 1]], "$db": voters.DB},
                             ok(n=Number(1, True)))


def baseline():
    yield from setup()
    yield write(1)
    for role in ("left", "right"):
        yield read(role, 1)
        yield sync_chaining.source(role, "primary")


def operations():
    yield from baseline()
    yield control(contact("primary", False), "disconnect")
    yield contact("right", False)
    yield write(2)
    yield read("left", 2, 1)
    probe = read("right", 1)
    probe = replace(probe, rules=(*probe.rules, "split.stale"))
    yield probe
    for _ in range(SAMPLES):
        yield control(probe, "sample", delay=INTERVAL)
    yield contact("right", False, wait=False)
    # The release test stops the receiver, writes a further marker, and
    # checks that the intervening source has it before the single request.
    yield control(write(3), "pause", *primary_catchup.pause("right"))
    yield read("left", 3, 2)
    yield probe
    yield sync_chaining.select("right", "left", "split.force")
    # Never poll for the outcome that the public comparison disputes.
    # Check the complete prefix once after a fixed exposure to the peer.
    result = read("right", 3)
    result = replace(result, rules=(*result.rules, "split.copied"),
                     review=SourceReview("split.unchanged", probe.expect))
    yield control(result, "release", primary_catchup.resume("right"), delay=AFTER_SECONDS)
    yield contact("primary", False, wait=False)
    yield contact("right", False, wait=False)
    yield configuration()
    yield sync_chaining.parameter("right", False)
    yield control(contact("right", True), "restore")
    yield contact("primary", True)
    yield write(4)
    for role in ("left", "right"):
        yield read(role, 4)
        yield sync_chaining.source(role, "primary")


def history():
    return History(NAME, tuple(operations()), replica.VOTERS)


def automatic():
    """The receiver has permission to chain, with no explicit sync request."""
    admin, override = sync_chaining.admin, sync_chaining.OVERRIDE
    yield from baseline()
    yield admin("right", "chain.override", {"setParameter": 1, override: True}, ok())
    for role in voters.ROLES:
        yield sync_chaining.parameter(role, role == "right")
        yield admin(role, "split.noops", {"getParameter": 1, "writePeriodicNoops": 1},
                    ok(writePeriodicNoops=True))

    yield control(contact("primary", False), "disconnect")
    yield contact("right", False)
    # Only the third voter is reachable. The release requires the upstream
    # transition to precede the write, without a manual hint.
    upstream = sync_chaining.source("right", "left")
    yield replace(upstream, rules=(*upstream.rules, "split.automatic"))
    marker = voters.write([ROWS[1]], collection=COLL)
    yield replace(marker, rules=(*voters.WIRE, "split.all"))
    for role in ("left", "right"):
        yield read(role, 2, 1)
    yield sync_chaining.source("right", "left", wait=False)
    yield contact("primary", False, wait=False)
    yield contact("right", False, wait=False)
    yield configuration()
    yield control(contact("right", True), "restore")
    yield contact("primary", True)
    yield admin("right", "chain.override", {"setParameter": 1, override: False}, ok())
    for role in voters.ROLES:
        yield sync_chaining.parameter(role, False)
    yield voters.write([ROWS[2]], collection=COLL)
    for role in ("left", "right"):
        yield read(role, 3, 2)


def histories():
    return [history(), History(AUTOMATIC, tuple(automatic()), replica.VOTERS)]
