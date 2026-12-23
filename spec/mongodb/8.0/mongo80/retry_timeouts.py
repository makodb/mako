"""Write concern deadlines on an initial operation and both old and new retry connections."""

from dataclasses import dataclass

from . import child_sessions, prepared, primary_catchup, replica, voters
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Long, Number, Ref, ok, require, fail

SUITE = "retry-timeouts"
NAME = "voter_retry_timeouts"
DB, COLLECTION = "wait_retry", "user"
SLOTS = (0, 1, 0, 0, 1)
ACTIONS = ("insert", "update", "delete", "findAndModify", "commit", "prepare", "abort", "commitPrepared")
ACK = {"w": "majority", "wtimeout": 200}
BARRIER = {"w": 3, "wtimeout": 15000}
STOP = primary_catchup.STOP
ONE = Number(1, True)


@dataclass(frozen=True)
class Replication:
    via: str
    request: dict
    expect: Contains
    increment: int = 0
    wait_ms: int = 0

    def wait_after(self, count):
        require(self.increment == 1 and Kind.NONNEGATIVE.accepts(count) and count < 2**31 - 1,
                "next private failpoint entry")
        request = {"waitForFailPoint": STOP, "timesEntered": int(count) + self.increment,
                   "maxTimeMS": self.wait_ms, "$db": "admin"}
        return primary_catchup.Fixture(self.via, request, ok())


def controls(enabled):
    command = {"configureFailPoint": STOP, "mode": "alwaysOn" if enabled else "off", "$db": "admin"}
    expected = ok(count=Kind.NONNEGATIVE) if enabled else ok()
    return tuple(Replication(via, command, expected, int(enabled), 30000 if enabled else 0)
                 for via in ("left", "right"))


@dataclass(frozen=True)
class Operation(voters.MemberStep):
    slot: int = 0
    before: tuple[Replication, ...] = ()


def issue(rule, body, reply, *, db=DB, slot=0, before=()):
    return Operation((*voters.WIRE, rule), {**body, "$db": db}, reply, slot=slot, before=before)


def timed(result):
    effective = Contains({"w": "majority", "wtimeout": Number(200, True), "provenance": "clientSupplied"})
    issue = Contains({"code": Number(64, True), "codeName": "WriteConcernFailed", "errmsg": Kind.NONEMPTY,
                      "errInfo": Contains({"wtimeout": True, "writeConcern": effective})})
    return Contains({**result.fields, "writeConcernError": issue}, ("writeErrors",))


def marker(seq, slot=0, *, barrier=False, resume=False):
    cmd = {"insert": "marker", "documents": [{"_id": seq}]}
    if barrier:
        cmd["writeConcern"] = BARRIER
    return issue("wait.marker", cmd, ok(n=ONE), slot=slot, before=controls(False) if resume else ())


def start_write(action):
    if action == "insert":
        return {"insert": COLLECTION, "documents": [{"_id": 10}, {"_id": 30}], "ordered": False}, ok(n=2)
    if action == "update":
        change = {"q": {"_id": 10}, "u": {"$inc": {"x": 1}}}
        return {"update": COLLECTION, "updates": [change], "ordered": False}, ok(n=1, nModified=1)
    if action == "delete":
        batch = [{"q": {"x": 1}, "limit": 1}, {"q": {"y": 1}, "limit": 1}]
        return {"delete": COLLECTION, "deletes": batch, "ordered": False}, ok(n=1)
    require(action == "findAndModify", "published single update")
    body = {"findAndModify": COLLECTION, "query": {"_id": 60}, "update": {"$inc": {"x": 1}},
            "new": True, "upsert": True}
    return body, ok(value={"_id": 60, "x": 1}, lastErrorObject=Contains({"n": 1, "upserted": 60,
                                                                        "updatedExisting": False}))


def transaction(action, meta, rows):
    number = {"commit": 80, "prepare": 100, "abort": 120, "commitPrepared": 140}[action]
    docs = [{"_id": number}, {"_id": number + 10}]
    body = {"insert": COLLECTION, "documents": docs, "ordered": False, **meta,
            "readConcern": {"level": "snapshot"}, "startTransaction": True}
    begin = [issue("wait.begin", body, ok(n=2))]
    stamp = "stamp" + str(number)
    if action in ("abort", "commitPrepared"):
        cmd = {prepared.SETUP: 1, **meta, "writeConcern": {"w": "majority"}}
        begin.append(issue("wait.prepare", cmd, ok(prepareTimestamp=Bind(stamp, Kind.LOGICAL_TIME)), db="admin"))
    if action == "prepare":
        return begin, {prepared.SETUP: 1}, ok(prepareTimestamp=Bind(stamp, Kind.LOGICAL_TIME))
    if action == "abort":
        return begin, {"abortTransaction": 1}, ok()
    rows.extend(docs)
    commit = {"commitTransaction": 1}
    if action == "commitPrepared":
        commit["commitTimestamp"] = Ref(stamp, Kind.LOGICAL_TIME)
    return begin, commit, ok()


def cycle(index, action, rows):
    require(0 <= index < len(ACTIONS) and ACTIONS[index] == action, "published sequence")
    slot, base = index + 1, index * 4
    meta = {"lsid": {"id": child_sessions.SID}, "txnNumber": Long(32 + index)}
    # The second connection has acknowledged an earlier operation.
    yield marker(base, slot, barrier=True)
    db = DB
    if action in ACTIONS[:4]:
        cmd, result = start_write(action)
        if action == "insert":
            rows.extend(cmd["documents"])
        elif action == "update":
            rows[0] = {"_id": 10, "x": 1}
        elif action == "delete":
            rows.pop(0)
        else:
            rows.append(result.fields["value"])
        rule = "wait.write"
    else:
        db = "admin"
        meta["autocommit"] = False
        setup, cmd, result = transaction(action, meta, rows)
        yield from setup
        rule = "wait.prepare" if action == "prepare" else "wait.finish"
    measured = {**cmd, **meta, "writeConcern": ACK}
    for i, channel in enumerate(SLOTS):
        if i == 3:
            yield marker(base + 1)
            yield marker(base + 2, slot)
        if i and action == "prepare":
            result = ok(prepareTimestamp=Ref("stamp100", Kind.LOGICAL_TIME))
        if i and action == "abort":
            result = fail(251)
        yield issue(rule, measured, timed(result), db=db, slot=slot if channel else 0,
                    before=controls(True) if i == 0 else ())
    # The same clients must still be usable after the timeout. Resume
    # replication, wait for all three members and resolve prepared state.
    yield marker(base + 3, barrier=True, resume=True)
    if action == "prepare":
        yield issue("wait.resolve", {"abortTransaction": 1, **meta, "writeConcern": {"w": "majority"}},
                    ok(), db="admin")
    query = {"find": COLLECTION, "sort": {"_id": 1}, "readConcern": {"level": "majority"}}
    yield issue("wait.rows", query, cursor(list(rows), DB + "." + COLLECTION), slot=slot)


def history():
    steps = list(voters.bootstrap().steps)
    change = {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": 1}, "writeConcern": {"w": "majority"}}
    steps.extend((issue("wait.default", change, ok(defaultWriteConcern=Contains({"w": ONE})), db="admin"),
                  issue("wait.collection", {"create": COLLECTION, "writeConcern": BARRIER}, ok()),
                  voters.MemberStep(**vars(child_sessions.start()))))
    rows = []
    for index, action in enumerate(ACTIONS):
        steps.extend(cycle(index, action, rows))
    steps.append(voters.MemberStep(**vars(child_sessions.end())))
    return History(NAME, tuple(steps), replica.VOTERS)
