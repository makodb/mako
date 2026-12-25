"""Shared 8.0 request metadata and its observable read-side consequences."""

from dataclasses import replace

from . import replica
from .placement import cursor
from .routing import admin
from .terms import Binary, Bind, Contains, History, Kind, Long, NamespaceIn, Number, Ref, Step, TimeFloor
from .terms import OneOf, SourceReview, fail, ok

SUITE = "request-metadata"
ROWS = [{"_id": i, "x": i} for i in range(3)]
COLL = "rows"
TERM = Ref("term", Kind.POSITIVE_INT64)
COMMITTED = Ref("committed", Kind.LOGICAL_TIME)
OP_TIME = {"ts": COMMITTED, "t": TERM}
KEY = Binary(bytes.fromhex("7712bcfd79ee4a88ba89e3e5ddcc20a1"), 4)
FRAME = ("wire.frame", "wire.body")


def wire(db, rule, cmd, reply):
    return Step((*FRAME, rule), {**cmd, "$db": db}, reply)


def seed(db):
    insert = {"insert": COLL, "documents": ROWS, "writeConcern": {"w": "majority"}}
    return wire(db, "insert.batch", insert, ok(n=len(ROWS)))


def reading(db):
    return {"find": COLL, "sort": {"_id": 1}}, cursor(ROWS, db + "." + COLL)


def read_modes():
    nearest = {"mode": "nearest"}
    secondary = {"mode": "secondaryPreferred"}
    primary = {"mode": "primary"}
    tags = [{"region": "absent"}, {}]
    max_age = "maxStalenessSeconds"
    hedge = {"enabled": True}
    cases = [
        ("tags", {**nearest, "tags": tags}, 0),
        ("secondary", {**secondary, "tags": tags}, 0),
        ("zero", {**secondary, max_age: 0}, 0),
        ("bound", {**secondary, max_age: 90}, 0),
        ("combined", {**nearest, "tags": tags, max_age: 91, "hedge": {}}, 0),
        ("hedged", {**nearest, "hedge": hedge}, 0),
        ("disabled", {**nearest, "hedge": {"enabled": False}}, 0),
        ("pretarg", {**nearest, "$_isPretargeted": True}, 0),
        ("bad_mode", {"mode": "unknown"}, None),
        ("no_mode", {"extra": True}, None),
        ("bad_tags", {**nearest, "tags": "x"}, None),
        ("primary_tags", {**primary, "tags": [{"region": "absent"}]}, None),
        ("primary_age", {**primary, max_age: 90}, None),
        ("primary_hedge", {**primary, "hedge": hedge}, 72),
        ("primary_empty", {**primary, "hedge": {}}, 72),
        ("bad_hedge", {**secondary, "hedge": "bad"}, 14),
        ("too_small", {**primary, max_age: 89}, 160),
        ("negative", {**secondary, max_age: -1}, None),
        ("large", {**secondary, max_age: Long(2**63 - 1)}, None),
        ("string", {**secondary, max_age: "ONE"}, None),
        ("wrong_type", 2, 14),
        ("pretarg_false", {**nearest, "$_isPretargeted": False}, 72),
        ("pretarg_type", {"mode": "primaryPreferred", "$_isPretargeted": "bad"}, 14),
    ]
    wrong = {"tags": ("tags", "x"), "secondary": ("mode", "unknown"), "bound": (max_age, "ONE"),
             "hedged": ("hedge", "bad"), "pretarg": ("$_isPretargeted", "bad")}
    for label, pref, code in cases:
        db = "pref_" + label
        count = {"count": COLL, "query": {"x": {"$gt": 0}}, "$readPreference": pref}
        reply = ok(n=Number(2, True)) if code == 0 else fail(code)
        steps = [seed(db)]
        if label in wrong:
            field, value = wrong[label]
            bad = {**count, "$readPreference": {**pref, field: value}}
            steps.append(wire(db, "shared.preference", bad, fail(None)))
        steps.append(wire(db, "shared.preference", count, reply))
        if code == 0:
            cmd, rows = reading(db)
            steps.append(wire(db, "shared.preference", {**cmd, "$readPreference": pref}, rows))
        yield History(db, tuple(steps), replica.ROUTER)


def wire_staleness():
    """Vary only seconds. A router with one primary can satisfy either mode."""
    for mode in ("secondaryPreferred", "nearest"):
        for width in (int, Long):
            db = "pref_seconds_" + mode + "_" + width.__name__
            steps = [seed(db)]
            cmd, rows = reading(db)
            for seconds in (-1, 1, 89, 0, 90, 91, 2**31 - 1):
                pref = {"mode": mode, "maxStalenessSeconds": width(seconds)}
                count = {"count": COLL, "query": {"x": {"$gt": 0}}, "$readPreference": pref}
                expected = fail(None) if seconds < 0 else fail(160) if 0 < seconds < 90 else ok(n=Number(2, True))
                attempt = wire(db, "shared.seconds", count, expected)
                if seconds <= 0:
                    attempt = replace(attempt, review=SourceReview("shared.lag_positive", fail(160)))
                steps.append(attempt)
                if seconds == 0 or seconds >= 90:
                    read = wire(db, "shared.seconds", {**cmd, "$readPreference": pref}, rows)
                    if seconds == 0:
                        read = replace(read, review=SourceReview("shared.lag_positive", fail(160)))
                    steps.append(read)
            yield History(db, tuple(steps), replica.ROUTER)


def lag_formats():
    from . import decimal128
    for tag, mode, seconds, code in (
            ("primary_int", "primary", 120, None), ("primary_long", "primary", Long(120), None),
            ("secondary_int", "secondary", 89, 160), ("secondary_long", "secondary", Long(89), 160),
            ("logical", "nearest", True, None), ("text", "nearest", "120", None),
            ("double", "nearest", 120.0, 0), ("decimal", "nearest", decimal128.parse("120"), 0)):
        db = "pref_lag_" + tag
        pref = {"mode": mode, "maxStalenessSeconds": seconds}
        cmd, rows = reading(db)
        rule = "shared.lag_value" if code == 0 else "shared.lag_reject"
        attempt = wire(db, rule, {**cmd, "$readPreference": pref}, rows if code == 0 else fail(code))
        if code == 0:
            attempt = replace(attempt, review=SourceReview("shared.lag_width", fail()))
        yield History(db, (seed(db), attempt), replica.ROUTER)


def clocks(profile, *, db=None):
    db = db or "shared_clock_" + profile
    signature = {"keyId": Bind("key", Kind.INT64), "hash": Bind("hash", Kind.BINARY)}
    saved = {"clusterTime": Bind("ct", Kind.LOGICAL_TIME), "signature": signature}
    stamp = Ref("ct", Kind.LOGICAL_TIME)
    outbound = {"clusterTime": stamp, "signature": {"keyId": Ref("key", Kind.INT64), "hash": Ref("hash", Kind.BINARY)}}
    initial = seed(db)
    inserted = ok(n=len(ROWS), operationTime=Bind("op", Kind.LOGICAL_TIME), **{"$clusterTime": saved})
    step = replace(initial, rules=(*initial.rules, "shared.clock"), expect=inserted)
    cmd, rows = reading(db)
    request = {**cmd, "$clusterTime": outbound, "readConcern": {"level": "majority", "afterClusterTime": Ref("op")}}
    updated = Contains({"clusterTime": TimeFloor(stamp),
                        "signature": {"keyId": Kind.INT64, "hash": Kind.BINARY}})
    fields = {**rows.fields, "operationTime": TimeFloor(Ref("op")), "$clusterTime": updated}
    read = wire(db, "shared.clock", request, replace(rows, fields=fields))
    return History(db, (step, read), profile)


def status():
    optime = Contains({"ts": Bind("committed", Kind.LOGICAL_TIME), "t": TERM})
    return admin("shared.status", {"replSetGetStatus": 1},
                 ok(myState=1, syncSourceHost="", syncSourceId=Number(-1, True),
                    term=Bind("term", Kind.POSITIVE_INT64),
                    optimes=Contains({"lastCommittedOpTime": optime})))


def await_data(*, db="shared_term"):
    ns = db + "." + COLL
    create = {"create": COLL, "capped": True, "size": 8192}
    find = {"find": COLL, "tailable": True, "awaitData": True, "batchSize": 2, "term": TERM}
    first = {"id": Bind("live", Kind.LIVE_CURSOR), "ns": ns, "firstBatch": ROWS[:2]}
    live = Ref("live", Kind.LIVE_CURSOR)
    steps = [wire(db, "shared.term", create, ok()), seed(db), status(),
             wire(db, "shared.term", find, ok(cursor=Contains(first)))]
    more = {"getMore": live, "collection": COLL, "batchSize": 2, "term": TERM,
            "lastKnownCommittedOpTime": OP_TIME, "maxTimeMS": 100}
    for batch in (ROWS[2:], []):
        reply = ok(cursor=Contains({"ns": ns, "id": live, "nextBatch": batch}))
        steps.append(wire(db, "shared.term", more, reply))
    kill = {"killCursors": COLL, "cursors": [live]}
    steps.append(wire(db, "cursor.kill", kill, ok(cursorsKilled=[live])))
    return History(db, tuple(steps), "replica")


def replication(kind, *, db=None):
    db = db or "shared_repl_" + kind
    cmd, rows = reading(db)
    time = Contains({"ts": TimeFloor(COMMITTED), "t": TERM})
    common = {"lastOpCommitted": time, "lastCommittedWall": Kind.WALL_TIME, "syncSourceIndex": -1}
    if kind == "set":
        field = "$replData"
        expected = {**common, "term": TERM, "lastOpVisible": time, "replicaSetId": Kind.OBJECT_ID,
                    "configVersion": Kind.POSITIVE, "isPrimary": True}
        request = {**cmd, "readConcern": {"level": "majority"}, field: 1}
    else:
        field = "$oplogQueryData"
        expected = {**common, "lastOpApplied": time, "lastOpWritten": time, "primaryIndex": 0,
                    "rbid": Kind.INTEGER}
        request = {**cmd, field: {}}
    data = Contains(expected)
    if kind == "oplog":
        # The serializer accepts a bare empty string. An empty HostAndPort
        # can retain the implicit database port, but never a host name.
        data = OneOf(tuple(Contains({**expected, "syncSourceHost": host}) for host in ("", ":27017")))
    reply = replace(rows, fields={**rows.fields, field: data})
    step = wire(db, "shared." + kind, request, reply)
    return History(db, (seed(db), status(), step), "replica")


def concern(label, fields, *, error=0):
    db = "shared_concern_" + label
    cmd, rows = reading(db)
    request = {**cmd, "readConcern": fields, "maxTimeMS": 5000}
    steps = [seed(db), status(), wire(db, "shared.concern", request, fail(error) if error else rows)]
    if label == "supplied":
        for field, value in (("level", Binary(b"wrong")), ("provenance", "unknown")):
            bad = {**request, "readConcern": {**fields, field: value}}
            steps.insert(-1, wire(db, "shared.concern", bad, fail(None if field == "level" else 2)))
    steps.append(wire(db, "shared.concern", cmd, rows))
    return History(db, tuple(steps), "replica")


def key(profile):
    db = "shared_key_" + profile
    cmd, rows = reading(db)
    read = wire(db, "shared.key", {**cmd, "clientOperationKey": KEY}, rows)
    lookup = [{"$currentOp": {"localOps": True}}, {"$match": {"operationKey": KEY}}]
    self = admin("shared.key", {"aggregate": 1, "pipeline": lookup, "cursor": {}, "clientOperationKey": KEY},
                 cursor([Contains({"operationKey": KEY})], NamespaceIn("admin")))
    return History(db, (seed(db), read, self), profile)


def histories():
    from . import declared_shared as types
    yield from read_modes()
    yield from wire_staleness()
    yield from lag_formats()
    for profile in ("replica", replica.ROUTER):
        yield clocks(profile)
        yield key(profile)
    yield await_data()
    yield replication("set")
    yield types.before(replication("oplog"), types.METADATA, "$oplogQueryData")
    yield concern("after", {"level": "majority", "afterOpTime": OP_TIME})
    yield concern("supplied", {"level": "majority", "provenance": "clientSupplied"})
    yield concern("bad_source", {"level": "local", "provenance": "unknown"}, error=2)
    yield concern("defaults", {"level": "majority", "$_waitLastStableRecoveryTimestamp": False,
                               "$_allowTransactionTableSnapshot": False})
