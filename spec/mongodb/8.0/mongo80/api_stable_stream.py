"""Strict time limits for change streams and ordinary continuations."""

from . import api_cursor_fields as cursor, api_strict_fields as api, operator_trials, placement, streams
from .terms import Bind, CollectionOf, Contains, History, Kind, Long, NamespaceIn, Ref, ok


SUITE = "stable-stream-options"
PREFIX = "api_stable_stream_"
WATCH = "api.stable_stream"
EXPANDED = "api.stream_expanded"
LIMIT = "api.more_limit"
CLIENT = "client.stable_stream"
COLL = cursor.COLL
HANDLE = Ref("watch", Kind.LIVE_CURSOR)
BUDGETS = (100, 150)


def database(label, driver):
    return ("c_" if driver else "w_") + PREFIX + label


def watch(whole, *, driver):
    label = "database" if whole else "collection"
    db = database(label, driver)
    seed = {"insert": COLL, "documents": cursor.ROWS, "writeConcern": {"w": "majority"}}
    steps = [api.command(WATCH, db, seed, ok(n=len(cursor.ROWS)))]

    def aggregate(stage):
        return {"aggregate": 1 if whole else COLL, "pipeline": [{"$changeStream": stage}], "cursor": {}}

    if whole:
        steps.append(api.excluded(EXPANDED, db, aggregate({"showExpandedEvents": True})))
    ns = Ref("scope") if whole else db + "." + COLL
    source = CollectionOf(ns, db) if whole else COLL
    first = Contains({"id": Bind(HANDLE.name, Kind.LIVE_CURSOR), "firstBatch": [],
                      "ns": Bind(ns.name, NamespaceIn(db)) if whole else ns, "postBatchResumeToken": Kind.TOKEN})
    steps.append(api.command(WATCH, db, aggregate({}), ok(cursor=first)))
    for ms in BUDGETS:
        request = {"getMore": HANDLE, "collection": source, "batchSize": 1, "maxTimeMS": ms}
        result = streams.empty_batch({**request, "$db": db})
        steps.append(api.command(WATCH, db, request, result))
    closed = ok(cursorsKilled=[HANDLE], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
    steps.append(api.command(WATCH, db, {"killCursors": source, "cursors": [HANDLE]}, closed))
    read = {"find": COLL, "sort": {"_id": 1}}
    steps.append(api.command(WATCH, db, read, placement.cursor(cursor.ROWS, db + "." + COLL)))
    plan = History(PREFIX + label, tuple(steps), profile="replica")
    return api.monitored(plan, CLIENT) if driver else plan


def ordinary(limited, *, driver):
    label = "denied" if limited else "control"
    db = database(label, driver)
    ns = db + "." + COLL
    seed = {"insert": COLL, "documents": cursor.ROWS}
    read = {"find": COLL, "sort": {"_id": 1}}
    first = Contains({"id": Bind(HANDLE.name, Kind.LIVE_CURSOR), "firstBatch": cursor.ROWS[:1], "ns": ns})
    more = {"getMore": HANDLE, "collection": COLL}
    reply = ok(cursor=Contains({"id": Long(0), "ns": ns, "nextBatch": cursor.ROWS[1:]}))
    if limited:
        more["maxTimeMS"] = 60000
        reply = operator_trials.failure(None)
    steps = (api.command(LIMIT, db, seed, ok(n=len(cursor.ROWS))),
             api.command(LIMIT, db, {**read, "batchSize": 1}, ok(cursor=first)),
             api.command(LIMIT, db, more, reply),
             api.command(LIMIT, db, read, placement.cursor(cursor.ROWS, ns)))
    plan = History(PREFIX + label, steps)
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for flag in (False, True):
        yield watch(flag, driver=driver)
        yield ordinary(flag, driver=driver)


def independent(plan, index):
    offset = int(plan.name.startswith("driver-"))
    # The excluded option and the empty-stage control own separate
    # statements. Only the latter can supply a continuation handle.
    if plan.name.endswith("_database"):
        if index == offset + 2:
            return True
        offset += 1
    return offset + 3 <= index < len(plan.steps)
