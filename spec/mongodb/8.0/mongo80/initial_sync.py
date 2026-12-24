"""Initial sync retry against a new source in a private three-process set."""

from dataclasses import dataclass, replace

from . import primary_catchup, replica, voters
from .placement import cursor
from .terms import Bag, Bind, ConfigReplyVersion, ConfigVersion, Contains, History, Kind, Number, Ref, fail, ok

SUITE = "initial-sync"
NAME = "initial_sync_retry"
FORCE = "forceSyncSourceCandidate"
BLOCK = "initialSyncHangBeforeSplittingControlFlow"
FINISH = "initialSyncHangBeforeFinish"
PRIMARY, DONOR, NEW = voters.HOSTS
VERSION = Ref("initialVersion", Kind.POSITIVE)
DB = "sync_check"
COLL = "items"
ROWS = [{"_id": 3, "label": "ready"}]


@dataclass(frozen=True)
class Controlled(voters.MemberStep):
    before: tuple[primary_catchup.Fixture, ...] = ()


def control(step, *settings):
    return Controlled(**{**vars(step), "member_event": "initial_sync"}, before=settings)


def configure(name, enable):
    request = {"configureFailPoint": name, "mode": "alwaysOn" if enable else "off", "$db": "admin"}
    if name == FORCE and enable:
        request["data"] = {"hostAndPort": PRIMARY}
    return primary_catchup.Fixture("right", request, ok())


def reached(name):
    request = {"waitForFailPoint": name, "timesEntered": 1, "maxTimeMS": 30000, "$db": "admin"}
    return primary_catchup.Fixture("right", request, ok())


def member(via, rule, body, expect, *, db="admin", pending=None):
    return voters.MemberStep((*voters.WIRE, rule), {**body, "$db": db}, expect, pending=pending, via=via)


def state(extra, *, source=PRIMARY):
    return ok(set=replica.SET_NAME, myState=5, syncSourceHost=source, initialSyncStatus=Contains(extra))


def suppressed():
    expected = ok(set=replica.SET_NAME, myState=5, syncSourceHost=PRIMARY)
    return replace(expected, absent=(*expected.absent, "initialSyncStatus"))


def attempt(source, status, prefix, repeat):
    # A completed report is immutable across status calls. The fixture
    # controls the source switch, never the number of network retries.
    def field(name, kind):
        return (Ref if repeat else Bind)(prefix + name, kind)

    return Contains({"syncSource": source, "durationMillis": field("Duration", Kind.NONNEGATIVE_INT32),
                     "status": status if status == "OK" else field("Failure", status),
                     "rollBackId": field("Rollback", Kind.POSITIVE),
                     "operationsRetried": field("Retries", Kind.NONNEGATIVE),
                     "totalTimeUnreachableMillis": field("Unreachable", Kind.NONNEGATIVE)})


def retried(*, repeat=False):
    attempts = [attempt(PRIMARY, Kind.FAILED_STATUS, "first", repeat), attempt(DONOR, "OK", "second", repeat)]
    return state({"failedInitialSyncAttempts": Number(1, True), "maxFailedInitialSyncAttempts": Number(10, True),
                  "initialSyncAttempts": attempts}, source=DONOR)


def history():
    # The first two nodes are initialized and fully caught up before
    # adding the third as a nonvoter. Only node zero can become primary.
    members = [{"_id": 0, "host": PRIMARY}, {"_id": 1, "host": DONOR, "priority": 0}]
    config = {"_id": replica.SET_NAME, "members": members}
    initial = "sync.initialize"
    steps = [member("initiator", initial, {"replSetInitiate": config}, ok())]
    for role, host in (("primary", PRIMARY), ("left", DONOR)):
        leader = host == PRIMARY
        steps.append(member(role, initial, {"hello": 1},
                            ok(isWritablePrimary=leader, secondary=not leader, me=host, primary=PRIMARY,
                               setName=replica.SET_NAME, hosts=[PRIMARY], passives=[DONOR])))
    write = {"insert": COLL, "documents": ROWS, "writeConcern": {"w": 2, "wtimeout": 15000}}
    steps.append(member("primary", initial, write, ok(n=Number(1, True)), db=DB))
    old = Contains({"_id": replica.SET_NAME, "version": ConfigReplyVersion(Bind(VERSION.name, VERSION.kind)),
                    "members": Bag([Contains({"_id": m["_id"], "host": m["host"]}) for m in members])})
    steps.append(member("primary", initial, {"replSetGetConfig": 1, "commitmentStatus": True},
                        ok(config=old, commitmentStatus=True)))
    added = {"_id": 2, "host": NEW, "priority": 0, "votes": 0}
    updated = {**config, "members": [*members, added], "version": ConfigVersion(VERSION, 1)}
    grow = member("primary", initial, {"replSetReconfig": updated, "maxTimeMS": 30000, "force": False}, ok())
    steps.append(control(grow, configure(BLOCK, True), configure(FORCE, True)))

    status = {"replSetGetStatus": 1}
    check = "sync.progress"
    before = state({"failedInitialSyncAttempts": Number(0, True), "initialSyncAttempts": []})
    steps.append(control(member("right", check, status, before), reached(BLOCK)))
    steps.append(member("right", check, {**status, "initialSync": 0}, suppressed()))
    steps.append(member("right", check, {**status, "initialSync": "t"}, fail(14)))
    steps.append(member("right", check, {**status, "initialSync": 1}, before))

    change = member("right", "sync.select", {"replSetSyncFrom": DONOR}, ok())
    steps.append(control(change, configure(FORCE, False)))
    steps.append(control(member("right", "sync.attempts", status, retried()),
                         configure(FINISH, True), configure(BLOCK, False), reached(FINISH)))
    steps.append(member("right", "sync.attempts", {**status, "initialSync": 1}, retried(repeat=True)))
    # An elected group can advertise the new member before it is readable.
    # Wait only for readiness, then check the final status and copied row.
    ready = ok(isWritablePrimary=False, secondary=True, me=NEW, setName=replica.SET_NAME)
    pending = ok(isWritablePrimary=False, secondary=False)
    joined = member("right", "sync.complete", {"hello": 1}, ready, pending=pending)
    steps.append(control(joined, configure(FINISH, False)))
    done = ok(set=replica.SET_NAME, myState=2)
    steps.append(member("right", "sync.complete", status,
                        replace(done, absent=(*done.absent, "initialSyncStatus"))))
    read = {"find": COLL, "filter": {}, "$readPreference": {"mode": "secondary"}}
    steps.append(member("right", "sync.complete", read, cursor(ROWS, DB + "." + COLL), db=DB))
    steps.append(voters.sync_rejection("left", NEW, 72, "upstream.nonvoter"))
    steps.append(member("left", "upstream.read", read, cursor(ROWS, DB + "." + COLL), db=DB))
    return History(NAME, tuple(steps), replica.VOTERS)
