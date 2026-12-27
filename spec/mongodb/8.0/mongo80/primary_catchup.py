"""Abort an election's catch-up window while a known write is unreplicated."""

from dataclasses import dataclass, replace

from . import replica, voters
from .terms import Bind, Contains, History, Increment, Kind, Number, Ref, ok, require


SUITE = "primary-catchup"
NAME = "voter_abort_during_catchup"
COLL = "election_progress"
STOP = "stopReplProducer"
ABORT = "numCatchUpsFailedWithReplSetAbortPrimaryCatchUpCmd"
REASONS = ("numCatchUpsSucceeded", "numCatchUpsAlreadyCaughtUp", "numCatchUpsSkipped",
           "numCatchUpsTimedOut", "numCatchUpsFailedWithError", "numCatchUpsFailedWithNewTerm", ABORT)


@dataclass(frozen=True)
class Fixture:
    """A private prerequisite checked separately from the observed operation."""
    via: str
    request: dict
    expect: Contains


@dataclass(frozen=True)
class Controlled(voters.MemberStep):
    before: tuple[Fixture, ...] = ()


def controlled(step, *fixtures):
    return Controlled(**{**vars(step), "member_event": "catchup"}, before=fixtures)


def pause(role):
    require(role in ("left", "right"), "one initial secondary")
    return (Fixture(role, {"configureFailPoint": STOP, "mode": "alwaysOn", "$db": "admin"}, ok(count=Number(0))),
            Fixture(role, {"waitForFailPoint": STOP, "timesEntered": 1, "maxTimeMS": 15000, "$db": "admin"}, ok()))


def resume(role):
    require(role in ("left", "right"), "one paused producer")
    return Fixture(role, {"configureFailPoint": STOP, "mode": "off", "$db": "admin"}, ok())


def metrics(phase):
    require(phase in ("before", "during", "after"), "election counter sample")

    def counts(when):
        fields = {}
        for key in ("numCatchUps", *REASONS):
            ref = Ref("election_" + key, Kind.COUNTER)
            increase = int((key == "numCatchUps" and when != "before") or (key == ABORT and when == "after"))
            fields[key] = Bind(ref.name, ref.kind) if phase == "before" else Increment(ref, increase)
        return ok(electionMetrics=Contains(fields))

    return voters.MemberStep((*voters.WIRE, "catchup.metrics"), {"serverStatus": 1, "$db": "admin"},
                             counts(phase), via="left", pending=counts("before") if phase == "during" else None)


def write(rows, count):
    require(count in (1, 2), "limited election acknowledgement")
    return voters.MemberStep((*voters.WIRE, "catchup.lag"),
                             {"insert": COLL, "documents": rows, "writeConcern": {"w": count, "wtimeout": 8000},
                              "$db": voters.DB}, ok(n=Number(len(rows), True)))


def history():
    seed = [{"_id": 1, "state": "all"}]
    majority = [{"_id": 2, "state": "replicated"}]
    local = [{"_id": i, "state": "original"} for i in (3, 4, 5)]
    final = [{"_id": 6, "state": "new"}]
    promote = Fixture("left", {"replSetStepUp": 1, "$db": "admin"}, ok())
    leader = voters.hello("left", "left")
    steps = [
        voters.write(seed, collection=COLL),
        voters.read("left", seed, [], collection=COLL),
        voters.read("right", seed, [], collection=COLL),
        controlled(write(majority, 2), *pause("right")),
        voters.read("left", seed + majority, seed, collection=COLL),
        voters.read("right", seed, collection=COLL),
        controlled(write(local, 1), *pause("left")),
        voters.read("primary", seed + majority + local, collection=COLL),
        voters.read("left", seed + majority, collection=COLL),
        metrics("before"),
        controlled(metrics("during"), promote),
        voters.status("left", "left"),
        voters.MemberStep((*voters.WIRE, "catchup.window"), {"hello": 1, "$db": "admin"},
                          ok(isWritablePrimary=False, me=voters.MEMBERS["left"], setName=voters.NAME), via="left"),
        voters.MemberStep((*voters.WIRE, "catchup.abort"), {"replSetAbortPrimaryCatchUp": 1, "$db": "admin"},
                          ok(), via="left"),
        metrics("after"),
        replace(leader, rules=(*leader.rules, "voter.successor"), pending=ok(isWritablePrimary=False)),
        voters.read("left", seed + majority, leader="left", collection=COLL),
        controlled(voters.write(final, via="left", collection=COLL), resume("left"), resume("right")),
    ]
    for role in ("left", "right", "primary"):
        steps.append(voters.status(role, "left"))
        step = voters.read(role, seed + majority + final, leader="left", collection=COLL)
        steps.append(replace(step, rules=(*step.rules, "catchup.survivors")))
    return History(NAME, tuple(steps), replica.VOTERS)
