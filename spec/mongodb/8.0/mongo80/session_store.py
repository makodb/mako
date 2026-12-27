"""The private session cache, periodic synchronization and durable visibility."""

from dataclasses import replace

from . import replica, stable
from .client import Call, ClientHistory
from .sessions import LIST_ONLY, Sessions, UNUSED
from .terms import Bind, Contains, History, Kind, Long, NamespaceIn, Ref, SourceReview, Step, fail, ok, require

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
    steps.append(Step((*WIRE, "session.stored"), listing(LIST_ONLY, everyone=True), batch([])))
    s.manage("endSessions", session)
    return replace(s.finish(), profile=replica.STORE)


NOVEL = ("single", "duplicates", "mixed", "empty", "end", "kill")


def local(identifier):
    pipeline = [{"$listLocalSessions": {"allUsers": True}}, {"$match": {"_id.id": identifier}}]
    return {"aggregate": 1, "pipeline": pipeline, "cursor": {}, "$db": "admin"}


def novel(case):
    """Separate a new administrative identifier from a listing-only negative control."""
    require(case in NOVEL, "unexpected session selector")
    s = Sessions("unknown_" + case)
    steps = s.model.steps
    active = s.start()
    steps.append(Step((*WIRE, "session.local"), local(active),
                      batch([record(active, Bind(OWNER.name, OWNER.kind))], local=True)))
    steps.append(Step((*WIRE, "session.unseen"), local(UNUSED), batch([], local=True)))
    steps.append(Step((*WIRE, "session.unseen"), listing(UNUSED), batch([])))
    if case in ("end", "kill"):
        s.manage(case + "Sessions", UNUSED)
    else:
        ids = {"single": [UNUSED], "mixed": [UNUSED, active], "duplicates": [UNUSED] * 4, "empty": []}
        s._admin("session.refresh_set", {"refreshSessions": [{"id": item} for item in ids[case]]}, ok())

    def observe(*, cached):
        cmd = local(UNUSED) if cached else listing(UNUSED, everyone=True)
        empty = batch([], local=cached)
        if case in ("empty", "end", "kill"):
            steps.append(Step((*WIRE, "session.unseen"), cmd, empty))
        else:
            # The manual's no-match statement does not decide the mixed case.
            public = None if case == "mixed" else SourceReview("session.refresh_missing", empty)
            steps.append(Step((*WIRE, "session.refresh_visible"), cmd,
                              batch([record(UNUSED)], local=cached), review=public))

    observe(cached=True)
    # This marker did not exist before the management command. Seeing it in
    # the store requires at least one synchronization after the command.
    marker = s.start()
    s.manage("refreshSessions", marker)
    steps.append(Step((*WIRE, "session.sync", "session.stored"), listing(marker),
                      batch([record(marker)]), pending=batch([])))
    steps.append(Step((*WIRE, "session.stored"), listing(active), batch([record(active)])))
    observe(cached=False)
    steps.append(Step((*WIRE, "session.stored"), listing(LIST_ONLY), batch([])))
    s.manage("endSessions", active, marker)
    return replace(s.finish(), profile=replica.STORE)


def unknowns():
    for case in NOVEL:
        yield novel(case)


def restrictions():
    req = listing(LIST_ONLY)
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
        command = listing(LIST_ONLY, everyone=everyone)
        db = command.pop("$db")
        request = {"api": "mongoc_collection_aggregate", "database": db, "collection": COLL,
                   "pipeline": command["pipeline"], "opts": {}}
        event = {"name": "aggregate", "database": db, "command": Contains(command, ("batchSize",))}
        expected = Contains({"events": [event], "success": True, "rows": []}, ("error",))
        calls.append(Call(("client.monitor", "client.stored"), "aggregate", request, expected))
    yield ClientHistory("driver-session_store", tuple(calls), "replica")
