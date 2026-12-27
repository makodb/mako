"""Internal collection-scan continuation in the pinned 8.0 release."""

from . import replica
from .locks import admin
from .placement import cursor
from .terms import Binary, Bind, Contains, History, Kind, LaterTime, Long, Millis, OneOf
from .terms import RecordAt, RecordBatch, Ref, Step, fail, ok

SUITE = "scan-resume"
ROWS = "rows"
PRESERVE = ("order", "token")
AFTER = "$_resumeAfter"
START = "$_startAt"
REQUEST = "$_requestResumeToken"
RID = "$recordId"
SYNC = "$initialSyncId"
FORWARD = {"$natural": 1}
UUID = Binary(bytes.fromhex("81fd547317474c9d8743f10642b3bb99"), 4)
BINARY = Binary(bytes.fromhex("d76df8"), 5)
REDACT = {"$redact": {"$cond": [{"$eq": ["$_id", -1]}, "$$PRUNE", "$$KEEP"]}}


def wire(db, rule, cmd, reply, **kwargs):
    return Step(("wire.frame", "wire.body", rule), {**cmd, "$db": db}, reply, **kwargs)


def position(index, key=RID):
    return RecordAt(Ref("order"), index, key)


def seed(db, *, clustered=False):
    options = {"clusteredIndex": {"key": {"_id": 1}, "unique": True}} if clustered else {}
    yield wire(db, "scan.base", {"create": ROWS, **options}, ok())
    docs = [{"_id": k} for k in (3, 0, 1, 2)]
    yield wire(db, "insert.batch", {"insert": ROWS, "documents": docs}, ok(n=4))
    if not clustered:
        request = {"find": ROWS, "sort": {"_id": 1}, "showRecordId": True}
        yield wire(db, "find.identity", request, cursor(Bind("order", RecordBatch(4)), db + "." + ROWS))


def query(op, size=10, *, collection=ROWS, redact=False, **options):
    args = {"batchSize": size} if op == "find" else {
        "pipeline": [REDACT] if redact else [], "cursor": {"batchSize": size}}
    return {op: collection, **args, "hint": FORWARD, REQUEST: True, **options}


def token(record):
    return OneOf(({RID: record}, {RID: record, SYNC: Kind.UUID}))


def batch(db, start, end, live=Long(0), *, save=None, more=False):
    rows = [{"_id": position(i, "_id")} for i in range(start, end)]
    fields = {"id": live, "ns": db + "." + ROWS, "nextBatch" if more else "firstBatch": rows}
    if save:
        fields["postBatchResumeToken"] = Bind(save, token(position(end - 1)))
    return ok(cursor=Contains(fields))


def kill(db, name, coll=ROWS):
    handle = Ref(name, Kind.LIVE_CURSOR)
    return wire(db, "cursor.kill", {"killCursors": coll, "cursors": [handle]},
                ok(cursorsKilled=[handle], cursorsUnknown=[], cursorsAlive=[], cursorsNotFound=[]))


def opening(db, op, *, redact=False, count=1):
    yield from seed(db)
    yield wire(db, "scan.next", query(op, count, redact=redact),
               batch(db, 0, count, Bind("first", Kind.LIVE_CURSOR), save="token"))


def resume(op, *, redact=False):
    db = "scan_live_" + op + ("_redact" if redact else "")
    steps = list(opening(db, op, redact=redact))
    steps.append(kill(db, "first"))
    steps.append(wire(db, "scan.next", query(op, 1, redact=redact, **{AFTER: Ref("token")}),
                      batch(db, 1, 2, Bind("next", Kind.LIVE_CURSOR), save="second")))
    handle = Ref("next", Kind.LIVE_CURSOR)
    more = {"getMore": handle, "collection": ROWS, "batchSize": 1}
    steps.append(wire(db, "scan.next", more, batch(db, 2, 3, handle, save="third", more=True)))
    steps.append(kill(db, "next"))
    steps.append(wire(db, "scan.next", query(op, redact=redact, **{AFTER: Ref("third")}),
                      batch(db, 3, 4)))
    return History(db, tuple(steps))


def restart():
    db = "scan_restart"
    steps = list(opening(db, "find", count=2))
    steps.append(admin("storage.flush", {"fsync": 1, "lock": False}, ok()))
    steps.append(wire(db, "scan.restart", query("find", **{AFTER: Ref("token")}), batch(db, 2, 4),
                      reopen_before=True, preserve=PRESERVE))
    return History(db, tuple(steps))


def deleted(op, index):
    db = "scan_delete_" + op + "_" + str(index)
    steps = list(opening(db, op, count=index + 1))
    steps.append(kill(db, "first"))
    exact = query(op, **{AFTER: Ref("token")})
    nearest = query(op, **{START: Ref("token")})
    suffix = batch(db, index + 1, 4)
    for field, cmd in ((AFTER, exact), (START, nearest)):
        if index == 0:
            bad = {**cmd, field: "string"}
            steps.append(wire(db, "declaration.scan_token", bad, fail(14)))
        steps.append(wire(db, "scan.missing", cmd, suffix))
    remove = {"delete": ROWS, "deletes": [{"q": {"_id": position(index, "_id")}, "limit": 1}]}
    steps.append(wire(db, "scan.missing", remove, ok(n=1)))
    steps.append(wire(db, "scan.missing", nearest, suffix))
    steps.append(wire(db, "scan.missing", exact, fail(211)))
    return History(db, tuple(steps))


def invalid(op, label, value, code, *, clustered=False, missing=False):
    db = "scan_error_" + op + "_" + label
    steps = [] if missing else list(seed(db, clustered=clustered))
    cmd = query(op, **{AFTER: value})
    steps.append(wire(db, "scan.type", cmd, fail(code)))
    steps.append(wire(db, "scan.type", {"explain": cmd}, ok() if code == 211 else fail(code)))
    return History(db, tuple(steps))


def malformed(op):
    db = "scan_malformed_" + op
    steps = list(seed(db))
    for field in (START, AFTER):
        bad = {RID: position(0), SYNC: UUID}
        for code, value in ((2, {**bad, "x": 1}), (8132701, bad)):
            steps.append(wire(db, "scan.syntax", query(op, 1, **{field: value}), fail(code)))
    return History(db, tuple(steps))


def exhausted():
    db = "scan_exhausted"
    steps = list(seed(db))
    cmd = query("find", **{AFTER: {RID: position(3)}})
    expected = ok(cursor=Contains({"ns": db + "." + ROWS, "id": Long(0), "firstBatch": [],
                                   "postBatchResumeToken": Bind("eof", token(None))}))
    steps.append(wire(db, "scan.eof", cmd, expected))
    steps.append(wire(db, "scan.eof", query("find", **{AFTER: Ref("eof")}), fail(211)))
    return History(db, tuple(steps))


def router():
    db = "scan_router"
    cmd = query("find", 1, **{AFTER: {RID: Long(1)}})
    variants = [{k: v for k, v in cmd.items() if k != omit} for omit in (AFTER, REQUEST, None)]
    return History(db, tuple(wire(db, "scan.router", v, fail(2)) for v in variants), replica.ROUTER)


def member():
    db = "scan_member"
    steps = list(seed(db))
    cmd = query("aggregate", 1)
    for variant in ({k: v for k, v in cmd.items() if k != "hint"}, {**cmd, "hint": {"_id": 1}}):
        steps.append(wire(db, "scan.member", variant, fail(2)))
    reply = ok(cursor=Contains({"id": Bind("initial", Kind.LIVE_CURSOR), "ns": db + "." + ROWS,
                                "firstBatch": [{"_id": position(0, "_id")}],
                                "postBatchResumeToken": Bind("saved", token(position(0)))}))
    steps.append(wire(db, "scan.member", cmd, reply))
    steps.append(kill(db, "initial"))
    steps.append(wire(db, "scan.member", {**cmd, AFTER: {RID: 1, SYNC: UUID}}, fail(2)))
    steps.append(wire(db, "scan.member", {**{k: v for k, v in cmd.items() if k != REQUEST},
                                         AFTER: Ref("saved")}, fail(2)))
    steps.append(wire(db, "scan.member", query("aggregate", **{AFTER: Ref("saved")}), batch(db, 1, 4)))
    return History(db, tuple(steps), "replica")


def timeseries(field):
    db = "scan_buckets_" + field[2:].lower()
    coll = "system.buckets." + ROWS
    docs = [{"_id": 0, "time": Millis(1700000000000)}]
    steps = [wire(db, "scan.bucket", {"create": ROWS, "timeseries": {"timeField": "time"}}, ok()),
             wire(db, "insert.batch", {"insert": ROWS, "documents": docs}, ok(n=1))]
    cmd = query("find", 1, collection=coll)
    ns = db + "." + coll
    first = {"id": Bind("first", Kind.LIVE_CURSOR), "ns": ns, "firstBatch": [Contains({"_id": Kind.OBJECT_ID})],
             "postBatchResumeToken": Bind("bucket", token(Kind.BINARY))}
    steps.append(wire(db, "scan.bucket", cmd, ok(cursor=Contains(first))))
    steps.append(kill(db, "first", coll))
    eof = {"id": Long(0), "ns": ns, "firstBatch": [], "postBatchResumeToken": Bind("eof", token(None))}
    steps.append(wire(db, "scan.bucket", {**cmd, field: Ref("bucket")}, ok(cursor=Contains(eof))))
    steps.append(wire(db, "scan.bucket", {**cmd, field: Ref("eof")}, fail(211)))
    steps.append(wire(db, "scan.bucket", {**cmd, field: {RID: Long(10)}}, fail(7738600)))
    steps.append(wire(db, "scan.bucket", query("find", **{field: {RID: BINARY}}), fail(168)))
    return History(db, tuple(steps))


def oplog():
    db = "scan_oplog"
    docs = [{"_id": i, "ans": 42} for i in range(3)]
    steps = [wire(db, "insert.batch", {"insert": ROWS, "documents": [doc]}, ok(n=1)) for doc in docs]
    ns = db + "." + ROWS
    for i, doc in enumerate(docs):
        query_filter = {"op": "i", "ns": ns, "o.ans": 42}
        last = Ref("ts" + str(i - 1))
        if i:
            query_filter["ts"] = {"$gt": last}
        cmd = query("find", 1, collection="oplog.rs", filter=query_filter)
        name = "ts" + str(i)
        handle = "reader" + str(i)
        stamp = Bind(name, LaterTime(last) if i else Kind.LOGICAL_TIME)
        row = Contains({"op": "i", "ns": ns, "o": doc, "ts": stamp})
        fields = {"id": Bind(handle, Kind.LIVE_CURSOR), "ns": "local.oplog.rs", "firstBatch": [row],
                  "postBatchResumeToken": {"ts": Ref(name)}}
        steps.append(wire("local", "scan.oplog", cmd, ok(cursor=Contains(fields))))
        steps.append(kill("local", handle, "oplog.rs"))
        if i == 0:
            steps.append(wire("local", "scan.oplog", {**cmd, AFTER: {"ts": Ref(name)}}, fail(2)))
    return History(db, tuple(steps), "replica")


def histories():
    for op in ("find", "aggregate"):
        yield resume(op)
        for index in range(4):
            yield deleted(op, index)
        yield malformed(op)
        yield invalid(op, "clustered", {RID: Long(2)}, 7738600, clustered=True)
        yield invalid(op, "absent", {RID: BINARY}, 211, clustered=True)
        yield invalid(op, "binary", {RID: BINARY}, 7738600)
        yield invalid(op, "null", {RID: None}, 211)
        yield invalid(op, "extra", {RID: None, "extra": None}, 2, missing=True)
        yield invalid(op, "string", "string", 14, missing=True)
    yield resume("aggregate", redact=True)
    yield exhausted()
    yield timeseries(AFTER)
    yield timeseries(START)
    yield member()
    yield oplog()
    yield router()
