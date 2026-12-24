"""Read visibility before and after replication on a private three-member set."""

from . import default_propagation as propagation, defaults, primary_catchup, replica, sessions, snapshot, voters
from .placement import cursor
from .sync_chaining import controlled
from .terms import Bag, Bind, Contains, History, IfPresent, Increment, Kind, LaterTime, Number, Ref
from .terms import SnapshotWindow, TimeFloor, fail, ok, require


COLL = "read_isolation"
NS = voters.DB + "." + COLL
COMMANDS = ("find", "aggregate", "count", "distinct")
SEED = Ref("committedSeed", Kind.LOGICAL_TIME)
# These handles are bound by LaterTime, a stricter predicate than the timestamp kind.
LOCAL = Ref("primaryWrite")
ACK = Ref("allVoters")
BEFORE = [{"_id": 0, "a": "seed"}]
AFTER = [*BEFORE, {"_id": 1, "a": "local"}]
FINAL = [*AFTER, {"_id": 2, "a": "all"}]
NAMES = ("voter_snapshot_lag", "voter_default_causal_lag", "voter_stale_defaults")


def pause(step, roles=("left", "right")):
    return controlled(step, *(item for role in roles for item in primary_catchup.pause(role)))


def resume(step, roles=("left", "right")):
    return controlled(step, *(primary_catchup.resume(role) for role in roles))


def insert(stamp, session=None):
    row, w, lower = {SEED: (BEFORE[0], 3, Kind.LOGICAL_TIME),
                     LOCAL: (AFTER[1], 1, LaterTime(SEED)), ACK: (FINAL[2], 3, LaterTime(LOCAL))}[stamp]
    concern = {"w": w, "wtimeout": 15000}
    cmd = {"insert": COLL, "documents": [row], "writeConcern": concern}
    if session is not None:
        cmd["lsid"] = {"id": session}
    reply = ok(n=Number(1, True), operationTime=Bind(stamp.name, lower))
    return voters.MemberStep((*voters.WIRE, "isolation.writes"), {**cmd, "$db": voters.DB}, reply)


def read(name, rule, rows, *, role="primary", level=None, at=None, after=None, session=None, stamp=None):
    require(name in COMMANDS and role in voters.ROLES, "direct replica set read")
    require(level in (None, "majority", "snapshot", "local"), "read level")
    require(level != "snapshot" or name in ("find", "aggregate"), "cursor snapshot reads")
    require(at is None or level == "snapshot" and after is None, "snapshot at one time")
    require(all(t in (None, SEED, LOCAL, ACK) for t in (at, after)), "known operation time")
    require(rows is not None or at == LOCAL or after == LOCAL, "deadline on a known uncommitted write")
    cmd = {"find": {"find": COLL, "filter": {}, "sort": {"_id": 1}},
           "aggregate": {"aggregate": COLL, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}},
           "count": {"count": COLL, "query": {"_id": {"$gte": 0}}},
           "distinct": {"distinct": COLL, "key": "a"}}[name]
    rc = {k: v for k, v in (("level", level), ("atClusterTime", at), ("afterClusterTime", after)) if v is not None}
    if rc:
        cmd["readConcern"] = rc
    if role != "primary":
        cmd["$readPreference"] = {"mode": "secondary"}
    if session is not None:
        cmd["lsid"] = {"id": session}
    if rows is None:
        cmd["maxTimeMS"] = 1000 if level == "snapshot" else 1500
        reply = Contains({**fail(50).fields, "codeName": "MaxTimeMSExpired"}, ("cursor", "values", "n"))
    else:
        cmd["maxTimeMS"] = 15000
        if name == "count":
            reply = ok(n=Number(len(rows), True))
        elif name == "distinct":
            reply = ok(values=Bag([row["a"] for row in rows]))
        else:
            reply = cursor(rows, NS)
        if level == "snapshot":
            require((at is not None) != (stamp is not None), "pinned or independently selected snapshot time")
            reply = snapshot.timestamped(reply, name, IfPresent(at) if at else stamp)
    return voters.MemberStep((*voters.WIRE, rule), {**cmd, "$db": voters.DB}, reply, via=role)


def baseline():
    yield insert(SEED)
    for member in voters.ROLES:
        yield read("find", "isolation.barrier", BEFORE, role=member, level="majority", after=SEED)


def snapshots():
    yield from baseline()
    yield pause(insert(LOCAL))
    for role in voters.ROLES:
        visible = AFTER if role == "primary" else BEFORE
        yield read("find", "isolation.local", visible, role=role, level="local")
        for name in ("find", "aggregate"):
            for rc in ({}, {"at": SEED}, {"after": SEED}):
                stamp = None if "at" in rc else SnapshotWindow(SEED, LOCAL)
                yield read(name, "isolation.snapshot", BEFORE, role=role, level="snapshot", stamp=stamp, **rc)
            for timing in ({"at": LOCAL}, {"after": LOCAL}):
                yield read(name, "isolation.wait_snapshot", None, role=role, level="snapshot", **timing)
        yield read("find", "isolation.local", visible, role=role, level="local")
    yield resume(insert(ACK))
    for role in voters.ROLES:
        yield read("find", "isolation.barrier", FINAL, role=role, level="majority", after=ACK)
        for name in ("find", "aggregate"):
            for t, rows in ((SEED, BEFORE), (LOCAL, AFTER), (ACK, FINAL)):
                yield read(name, "isolation.retained", rows, role=role, level="snapshot", at=t)
            yield read(name, "isolation.retained", FINAL, role=role, level="snapshot",
                       after=LOCAL, stamp=TimeFloor(ACK))


def count(level, *, before):
    require(level in ("majority", "local"), "inherited read level")
    base = Ref("inherited_" + level, Kind.COUNTER)
    expected = Bind(base.name, base.kind) if before else Increment(base, 1)
    path = Contains({"noneInfo": Contains({"CWRC": Contains({level: expected})})})
    command = {"serverStatus": 1, "defaultRWConcern": False, "$db": "admin"}
    result = ok(readConcernCounters=Contains({"nonTransactionOps": path}))
    return voters.MemberStep((*voters.WIRE, "isolation.counter"), command, result)


def inherited(state, level):
    merged = "local" if level == "available" else level
    if level == "available":
        yield propagation.member(state.advance(read={"level": level}), "primary", "primary")
    yield count(merged, before=True)
    yield read("find", "isolation.merged", FINAL, after=ACK)
    yield count(merged, before=False)


def causal():
    d = propagation.Revisions("causal")
    yield propagation.member(d.advance(read={"level": "majority"}), "primary", "primary")
    yield from baseline()
    owner = sessions.Sessions("causal")
    session = owner.start()
    yield voters.MemberStep(**vars(owner.model.steps.pop()))
    yield pause(insert(LOCAL, session))
    for name in COMMANDS:
        yield read(name, "isolation.default", BEFORE)
        yield read(name, "isolation.majority", BEFORE, level="majority")
        yield read(name, "isolation.local", AFTER, level="local", after=LOCAL)
        yield read(name, "isolation.wait_default", None, after=LOCAL)
        yield read(name, "isolation.wait_majority", None, level="majority", after=LOCAL)
    yield read("find", "isolation.causal", None, session=session, after=LOCAL)
    yield read("find", "isolation.default", BEFORE)
    yield resume(insert(ACK))
    for name in COMMANDS:
        yield read(name, "isolation.released", FINAL, after=LOCAL)
        yield read(name, "isolation.released", FINAL, level="majority", after=LOCAL)
    yield read("find", "isolation.causal", FINAL, session=session, after=LOCAL)
    owner.manage("endSessions", session)
    yield voters.MemberStep(**vars(owner.model.steps.pop()))
    yield from inherited(d, "majority")
    yield from inherited(d, "available")
    yield propagation.member(d.advance(read={"level": "majority"}), "primary", "primary")


def stale():
    d = propagation.Revisions("stale")
    yield propagation.member(d.advance(read={"level": "local"}, write=defaults.MAJORITY), "primary", "primary")
    first = d.snapshots()
    yield from baseline()
    for role in voters.ROLES:
        for step in first.values():
            yield propagation.member(step, role, "primary")
    changed = d.advance(read={"level": "majority"}, write={"w": 2, "wtimeout": 5000})
    yield pause(propagation.member(changed, "primary", "primary"), ("right",))
    later = d.snapshots()
    for role in ("primary", "left"):
        for cache in (False, True):
            previous = None if role == "primary" else first[cache].expect
            yield propagation.member(later[cache], role, "primary", previous=previous, rule=propagation.WAIT)
    for cache in (True, False, True):
        yield propagation.member(first[cache], "right", "primary", rule="isolation.stale")
    for cache in (True, False):
        step = propagation.member(later[cache], "right", "primary",
                                  previous=first[cache].expect, rule=propagation.WAIT)
        yield resume(step, ("right",)) if cache else step
    for role in voters.ROLES:
        for view in later.values():
            yield propagation.member(view, role, "primary", rule="isolation.rejoin")


def histories():
    return [History(name, tuple(sequence()), replica.VOTERS)
            for name, sequence in zip(NAMES, (snapshots, causal, stale), strict=True)]
