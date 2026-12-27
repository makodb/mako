"""Write concern deadlines on an initial operation and both old and new retry connections."""

from dataclasses import dataclass, replace

from . import child_sessions, named_concerns, prepared, primary_catchup, replica, voters
from .placement import cursor
from .terms import Bag, ConfigReplyVersion, ConfigVersion
from .terms import Bind, Contains, History, Kind, Long, Metric, Number, Ref, ok, require, fail

SUITE = "retry-timeouts"
NAME = "voter_retry_timeouts"
DB, COLLECTION = "wait_retry", "user"
SLOTS = (0, 1, 0, 0, 1)
ACTIONS = ("insert", "update", "delete", "findAndModify", "commit", "prepare", "abort", "commitPrepared")
ACK = {"w": "majority", "wtimeout": 200}
BARRIER = {"w": 3, "wtimeout": 15000}
STOP = primary_catchup.STOP
POLL = "setSmallOplogGetMoreMaxTimeMS"
ONE = Number(1, True)
REGIONAL = "multiRegion"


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


def polling(enabled):
    command = {"configureFailPoint": POLL, "mode": "alwaysOn" if enabled else "off", "$db": "admin"}
    return tuple(Replication(via, command, ok()) for via in ("left", "right"))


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


def concern_error(result, w, provenance, code):
    require(code in (64, 100) and provenance in ("clientSupplied", "customDefault"), "known concern failure")
    level = Number(w, True) if type(w) is int else w
    effective = Contains({"w": level, "wtimeout": Number(200, True), "provenance": provenance})
    if code == 64:
        name = "WriteConcernFailed"
        info = Contains({"wtimeout": True, "writeConcern": effective})
    else:
        name = "UnsatisfiableWriteConcern"
        info = Contains({"writeConcern": effective}, ("wtimeout",))
    error = Contains({"code": Number(code, True), "codeName": name, "errmsg": Kind.NONEMPTY, "errInfo": info})
    return Contains({**result.fields, "writeConcernError": error}, ("writeErrors",))


def timed(result):
    return concern_error(result, "majority", "clientSupplied", 64)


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


def metrics(*, waits=None, elapsed=None, timeouts=0, inherited=0, impossible=0):
    baseline = waits is None

    def field(name, delta, kind=Kind.COUNTER):
        return Bind(name, kind) if baseline else Metric(Ref(name, kind), delta)

    stats = Contains({"num": field("waitCount", waits, Kind.NONNEGATIVE),
                      "totalMillis": field("waitMillis", elapsed, Kind.NONNEGATIVE)})
    source = Contains({"wtimeouts": field("defaultTimeouts", inherited),
                       "unsatisfiable": field("defaultImpossible", impossible)})
    values = Contains({"wtime": stats, "wtimeouts": field("wcTimeouts", timeouts), "default": source})
    return issue("wait.counters", {"serverStatus": 1}, ok(metrics=Contains({"getLastError": values})),
                 db="admin")


def metric_operations():
    """Check waiting time separately from timeout and impossibility counters."""
    table = "concerns"

    def change(w):
        body = {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": w, "wtimeout": 200},
                "writeConcern": {"w": 1}}
        return issue("wait.change", body, ok(defaultWriteConcern=Contains({"w": Number(w, True),
                                                                         "wtimeout": Number(200, True)})),
                     db="admin")

    def insert(key, w, *, explicit=True, error=0, before=()):
        body = {"insert": table, "documents": [{"_id": key}]}
        if explicit:
            body["writeConcern"] = {"w": w, "wtimeout": 200}
        result = ok(n=ONE)
        if error in (64, 100):
            provenance = "clientSupplied" if explicit else "customDefault"
            result = concern_error(result, w, provenance, error)
        elif error:
            result = fail(error)
        return issue("wait.counted", body, result, before=before)

    yield issue("wait.collection", {"create": table, "writeConcern": BARRIER}, ok())
    yield metrics()
    yield insert(1, 1)
    yield metrics(waits=0, elapsed=0)
    yield insert(2, -11, error=9)
    yield metrics(waits=0, elapsed=0)
    yield insert(3, 2)
    yield metrics(waits=1)
    yield insert(4, 4, error=100)
    yield metrics(waits=2)
    yield change(2)
    yield insert(5, 2, error=64, before=controls(True))
    yield metrics(waits=3, timeouts=1)
    yield insert(6, 2, error=64, explicit=False)
    yield metrics(waits=4, timeouts=2, inherited=1)
    yield replace(change(4), before=controls(False))
    yield insert(7, 4, error=100)
    yield metrics(waits=5, timeouts=2, inherited=1)
    yield insert(8, 4, error=100, explicit=False)
    yield metrics(waits=6, timeouts=2, inherited=1, impossible=1)
    yield change(1)
    yield marker(1000, barrier=True)
    rows = [{"_id": k} for k in (1, 3, 4, 5, 6, 7, 8)]
    request = {"find": table, "sort": {"_id": 1}, "readConcern": {"level": "majority"}}
    yield issue("wait.distinct", request, cursor(rows, DB + "." + table))


def configure_regions():
    version = Ref("modeRevision", Kind.POSITIVE)
    revised = ConfigVersion(version, 1)
    members = [{"_id": voters.MEMBER_IDS[role], "host": voters.MEMBERS[role],
                "tags": {"region": "eu" if role == "right" else "us"}} for role in voters.ROLES]
    settings = {"getLastErrorModes": {REGIONAL: {"region": 2}}, "chainingAllowed": False}
    previous = Contains({"_id": voters.NAME, "version": ConfigReplyVersion(Bind(version.name, version.kind)),
                         "members": Bag([Contains({**m, "tags": {}}) for m in members])})
    get = {"replSetGetConfig": 1, "commitmentStatus": True}
    yield issue("region.config", get, ok(config=previous, commitmentStatus=True), db="admin")
    config = {"_id": voters.NAME, "version": revised, "members": members, "settings": settings}
    command = {"replSetReconfig": config, "maxTimeMS": 30000, "force": False}
    yield issue("region.install", command, ok(), db="admin")
    yield marker(2000, barrier=True)
    actual = Contains({**config, "version": ConfigReplyVersion(revised), "members": Bag([Contains(m) for m in members]),
                       "settings": Contains(settings)})
    yield issue("region.config", get, ok(config=actual, commitmentStatus=True), db="admin")
    for role, member in zip(voters.ROLES, members, strict=True):
        hello = voters.hello(role)
        before = replace(hello.expect, fields={**hello.expect.fields, "setVersion": ConfigVersion(version)},
                         absent=(*hello.expect.absent, "tags"))
        expected = replace(hello.expect, fields={**hello.expect.fields, "tags": member["tags"],
                                                 "setVersion": revised})
        yield replace(hello, rules=(*hello.rules, "region.advertise"), expect=expected, pending=before)


def tagged_operations():
    """Separate the number of acknowledgments from the number of distinct tag values."""
    table = "regional"
    yield from configure_regions()

    def read_setting(w):
        level = Number(w, True) if type(w) is int else w
        return Contains({"w": level, "wtimeout": Number(200, True)})

    def default(w, effective, error=None):
        body = {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": w, "wtimeout": 200},
                "writeConcern": {"w": "majority", "wtimeout": 15000}}
        current = read_setting(effective)
        reply = replace(fail(error), absent=("writeConcernError", "writeErrors")) if error else ok(
            defaultWriteConcern=current)
        yield issue("region.default", body, reply, db="admin")
        yield issue("region.get", {"getDefaultRWConcern": 1},
                    ok(defaultWriteConcern=current, defaultWriteConcernSource="global"), db="admin")

    def insert(key, concern=None, error=None, *, before=(), stamp=None):
        body = {"insert": table, "documents": [{"_id": key}]}
        if concern is not None:
            body["writeConcern"] = concern
        reply = ok(n=ONE)
        if error == 9:
            reply = replace(fail(error), absent=("writeConcernError", "writeErrors"))
        elif error == 79:
            reply = named_concerns.unknown(reply, concern["w"])
        elif error == 64:
            source = "customDefault" if concern is None else "clientSupplied"
            reply = concern_error(reply, REGIONAL, source, error)
        else:
            require(error is None, "known tag result")
        if stamp:
            reply = replace(reply, fields={**reply.fields, "operationTime": Bind(stamp, Kind.LOGICAL_TIME)})
        return issue("region.insert", body, reply, before=before)

    def read(role, keys, stamp):
        level = {"level": "majority", "afterClusterTime": Ref(stamp, Kind.LOGICAL_TIME)}
        body = {"find": table, "sort": {"_id": 1}, "readConcern": level, "maxTimeMS": 20000}
        if role != "primary":
            body["$readPreference"] = {"mode": "secondary"}
        return replace(issue("region.rows", body, cursor([{"_id": k} for k in keys], DB + "." + table)), via=role)

    yield issue("wait.collection", {"create": table, "writeConcern": BARRIER}, ok())
    yield from default("majority", "majority")
    yield from default(1, 1)
    yield from default(True, 1, 9)
    yield from default("1", 1, 79)
    yield from default("bajority", 1, 79)
    yield from default(REGIONAL, REGIONAL)
    yield insert(1, {"w": "majority", "wtimeout": 15000})
    yield insert(2, {"w": 1})
    yield insert(3, {"w": True}, 9)
    yield insert(4, {"w": "1"}, 79)
    yield insert(5, {"w": "bajority"}, 79)
    yield insert(6, {"w": REGIONAL, "wtimeout": 15000})
    yield insert(7, BARRIER, stamp="beforeRegionPause")
    first = (1, 2, 4, 5, 6, 7)
    yield read("right", first, "beforeRegionPause")

    def remote(enable):
        return tuple(c for c in controls(enable) if c.via == "right")

    yield insert(8, {"w": 2, "wtimeout": 15000}, before=remote(True))
    yield insert(9, {"w": REGIONAL, "wtimeout": 200}, 64)
    yield insert(10, error=64)
    yield insert(11, {"w": 2, "wtimeout": 15000}, stamp="localRegionOnly")
    yield read("left", (*first, 8, 9, 10, 11), "localRegionOnly")
    yield read("right", first, "beforeRegionPause")
    yield insert(12, {"w": REGIONAL, "wtimeout": 15000}, before=remote(False))
    yield insert(13, stamp="restoredRegion")
    for role in voters.ROLES:
        yield read(role, (*first, 8, 9, 10, 11, 12, 13), "restoredRegion")
    yield from default(1, 1)


def history():
    steps = list(voters.bootstrap().steps)
    change = {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": 1}, "writeConcern": {"w": "majority"}}
    steps.extend((issue("wait.default", change, ok(defaultWriteConcern=Contains({"w": ONE})),
                        db="admin", before=polling(True)),
                  issue("wait.collection", {"create": COLLECTION, "writeConcern": BARRIER}, ok()),
                  voters.MemberStep(**vars(child_sessions.start()))))
    rows = []
    for index, action in enumerate(ACTIONS):
        steps.extend(cycle(index, action, rows))
    steps.extend(metric_operations())
    steps.extend(tagged_operations())
    steps.append(Operation(**vars(child_sessions.end()), before=polling(False)))
    return History(NAME, tuple(steps), replica.VOTERS)
