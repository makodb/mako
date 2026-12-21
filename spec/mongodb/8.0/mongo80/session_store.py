"""The private session cache, periodic synchronization and durable visibility."""

from dataclasses import replace

from . import replica, stable
from .client import Call, ClientHistory
from .sessions import Sessions, UNUSED
from .terms import Bind, Contains, History, Kind, Long, NamespaceIn, Ref, Step, fail, ok, require

REFRESH_MS = 1000
WIRE = ("wire.frame", "wire.body")
COLL = "system.sessions"
NS = "config." + COLL
STAGE = "$listSessions"
OWNER = Ref("session_owner", Kind.BINARY)


def bootstrap():
    # Observe one completed sync before making any assertion about a fresh
    # local record. An election alone does not establish a cache interval.
    base = replica.bootstrap()
    probe = Sessions("cache_epoch")
    session = probe.start()
    probe.manage("refreshSessions", session)
    expected = batch([record(session, Bind(OWNER.name, OWNER.kind))])
    probe.model.steps.append(Step((*WIRE, "session.sync", "session.stored"), listing(session),
                                  expected, pending=batch([])))
    probe.manage("endSessions", session)
    return replace(base, name=replica.STORE_INIT, profile=replica.STORE,
                   steps=base.steps + probe.finish().steps)


def batch(rows, *, local=False):
    ns = NamespaceIn("admin") if local else NS
    return ok(cursor=Contains({"ns": ns, "id": Long(0), "firstBatch": rows}))


def record(session, owner=OWNER):
    return Contains({"_id": Contains({"id": session, "uid": owner}), "lastUse": Kind.WALL_TIME})


def listing(session, *, everyone=False):
    require(type(everyone) is bool, "explicit selector")
    pipeline = [{STAGE: {"allUsers": True} if everyone else {}}, {"$match": {"_id.id": session}}]
    return {"aggregate": COLL, "pipeline": pipeline, "cursor": {}, "$db": "config"}


def synced(reopen=False):
    s = Sessions("store_restart" if reopen else "store_sync")
    steps = s.model.steps
    session = s.start()
    s.manage("refreshSessions", session)
    local = [{"$listLocalSessions": {"allUsers": True}}, {"$match": {"_id.id": session}}]
    steps.append(Step((*WIRE, "session.local"), {"aggregate": 1, "pipeline": local, "cursor": {}, "$db": "admin"},
                      batch([record(session, Bind(OWNER.name, OWNER.kind))], local=True)))
    expected = batch([record(session)])
    steps.append(Step((*WIRE, "session.sync", "session.stored"), listing(session), expected, pending=batch([])))
    select = {"find": COLL, "filter": {"_id.id": session}, "$db": "config"}
    steps.append(Step((*WIRE, "session.records"), select, expected))
    if reopen:
        steps.append(Step((*WIRE, "storage.flush"), {"fsync": 1, "$db": "admin"}, ok()))
        steps.append(replace(bootstrap().steps[1], reopen_before=True, preserve=(session.name, OWNER.name)))
        steps.append(Step((*WIRE, "session.reopen", "session.stored"), listing(session), expected))
        steps.append(Step((*WIRE, "session.records"), select, expected))
    steps.append(Step((*WIRE, "session.stored"), listing(session, everyone=True), expected))
    steps.append(Step((*WIRE, "session.stored"), listing(UNUSED, everyone=True), batch([])))
    s.manage("endSessions", session)
    return replace(s.finish(), profile=replica.STORE)


def restrictions():
    req = listing(UNUSED)
    misplaced = {**req, "pipeline": [{"$limit": 1}, *req["pipeline"]]}
    yield History("sessions-store_position", (Step((*WIRE, "session.position"), misplaced, fail()),), "replica")
    strict = Step((*WIRE, "api.strict"), {**req, **stable.STRICT}, stable.error("api.strict"))
    yield History("sessions-store_strict", (strict,), "replica")
    s = Sessions("store_txn")
    session = s.start()
    first = {**req, "lsid": {"id": session}, "txnNumber": Long(1), "startTransaction": True,
             "autocommit": False}
    s.model.steps.append(Step((*WIRE, "session.transaction"), first, fail()))
    s.manage("endSessions", session)
    yield s.finish()


def clients():
    calls = []
    for everyone in (False, True):
        command = listing(UNUSED, everyone=everyone)
        db = command.pop("$db")
        request = {"api": "mongoc_collection_aggregate", "database": db, "collection": COLL,
                   "pipeline": command["pipeline"], "opts": {}}
        event = {"name": "aggregate", "database": db, "command": Contains(command, ("batchSize",))}
        expected = Contains({"events": [event], "success": True, "rows": []}, ("error",))
        calls.append(Call(("client.monitor", "client.stored"), "aggregate", request, expected))
    yield ClientHistory("driver-session_store", tuple(calls), "replica")
