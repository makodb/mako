"""Recover from a real CursorNotFound after an acknowledged killCursors."""

from . import bulk_counts, stable_client, stream_initial, stream_positions
from .stream_client import WatchClient
from .terms import Bind, IfPresent, Kind, Long, Ref, fail, ok, same_pattern

PREFIX = "driver-stream_expired_"
OPEN = "client.expired_open"
MIDDLE = "client.expired_middle"
KILL = "client.expired_close"
START = "client.expired_start"
RESUME = "client.expired_resume"
RULES = (OPEN, MIDDLE, KILL, START, RESUME)
TAIL = {"$match": {"operationType": "insert"}}


def aggregate(c, option, mark, session):
    stage = {"$changeStream": {option: mark}}
    command = {"aggregate": c.collection, "pipeline": [stage, TAIL],
               "cursor": {"batchSize": 0}, "lsid": {"id": session}}
    return c.command(command, ("maxAwaitTimeMS", "maxTimeMS"))


def history(delivered):
    c = WatchClient("expired_" + ("after" if delivered else "before"))
    stream_initial.previous(c)
    c.batch_size = 0
    c.lsid, c.cursor = Ref("secondSession"), Ref("secondCursor")
    opts = {"startAfter": stream_initial.MARK, "batchSize": 0, "maxAwaitTimeMS": Long(250)}
    request = {"collection": c.collection, "pipeline": [TAIL], "opts": opts, "observeStream": True}
    start = aggregate(c, "startAfter", stream_initial.MARK, Bind(c.lsid.name, Kind.UUID4))
    c.stream("collection_watch", OPEN, request=request, commands=[start],
             batches=c.batch(Bind(c.cursor.name, Kind.LIVE_CURSOR), 0, opening=True))
    c.opened = True
    c.status()
    c.check_token()
    if delivered:
        middle = {"_id": 2}
        c.insert([middle])
        c.stream("change_stream_next", MIDDLE, request={"observeStream": True},
                 commands=[c.continuation(c.cursor)], batches=c.batch(c.cursor, 1),
                 event=stream_positions.inserted(c, middle, Kind.TOKEN))
        c.status()
        c.check_token()

    prior = c.cursor
    kill = {"killCursors": c.collection, "cursors": [prior]}
    closed = ok(cursorsKilled=[prior], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
    c.calls.append(bulk_counts.command(KILL, c.db, kill, closed))
    doc = {"_id": 3}
    c.insert([doc])
    request_id = "expiredRequest"
    first = {**c.continuation(prior), "requestId": Bind(request_id, Kind.INT64)}
    cleanup = c.command({**kill, "lsid": {"id": c.lsid}})
    reopen = aggregate(c, "resumeAfter" if delivered else "startAfter", c.token, c.lsid)
    c.cursor = Ref("reopened")
    commands = [first, IfPresent(cleanup), reopen, c.continuation(Bind(c.cursor.name, Kind.LIVE_CURSOR))]
    empty = {"id": c.cursor, "ns": c.ns, "count": 0, "postBatchResumeToken": Kind.TOKEN}
    c.stream("change_stream_next", RESUME if delivered else START, commands=commands,
             request={"observeStream": True, "observeCheckout": True},
             checkoutFailures=[{"requestId": Ref(request_id), "reply": fail(43)}],
             batches=[empty, *c.batch(c.cursor, 1)], event=stream_positions.inserted(c, doc, Kind.TOKEN))
    c.status()
    c.check_token()
    return c.finish()


def histories():
    yield from stable_client.ordinary(history(delivered) for delivered in (False, True))


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
