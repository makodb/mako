"""Aggregate failures and failed cursor cleanup during change stream resume."""

from . import server_faults, server_writes, stable_client, stream_expired, stream_positions, watch_failures
from .stream_client import WatchClient
from .terms import Bind, Contains, Kind, Ref, ok

SUITE = "change-streams/prose/recovery"
OPEN = "client.fault_stream_open"
STOP = "client.fault_stream_stop"
CLEANUP = "client.fault_stream_cleanup"
STATUS = "client.fault_stream_status"
OBSERVE = {"observeAttempts": True, "observeServerReplies": True}
ERROR = {"error": {"code": 43}}


def control(c, number, position, commands, start):
    # Each selected command executes at most once within the bounded call.
    count = len(commands)
    point = {"configureFailPoint": "failCommand", "mode": {"times": count},
             "data": {"failCommands": commands, "errorCode": 43}}
    plan, = stable_client.ordinary([c.finish()])
    return server_faults.with_control(plan, SUITE, number, position, point, start, start + 1,
                                      count, shared=True, owner="client")


def opening():
    c = WatchClient("recovery_open")
    c.db = "contract"
    request = {**OBSERVE, "collection": c.collection, "pipeline": [], "opts": {"batchSize": 0}}
    cmd = {"aggregate": c.collection, "pipeline": [{"$changeStream": {}}], "cursor": {"batchSize": 0},
           "lsid": {"id": Kind.UUID4}}
    events = [c.command(cmd)]
    start = len(c.calls)
    c.stream("collection_watch", OPEN, request=request, commands=events,
             attemptEvents=server_writes.callbacks(events, [ERROR], []))
    c.opened = True
    watch_failures.status(c, STATUS, 43)
    return control(c, 4, 0, ["aggregate"], start)


def continuation(*, cleanup, pending=True):
    c = WatchClient("recovery_" + ("cleanup" if cleanup else "stop"))
    c.watch([stream_expired.TAIL], batch_size=0)
    doc = {"_id": 1}
    if pending:
        c.insert([doc])
    start = len(c.calls)
    old = c.cursor
    kill = c.command({"killCursors": c.collection, "cursors": [old], "lsid": {"id": c.lsid}})
    resume = stream_expired.aggregate(c, "resumeAfter", c.token, c.lsid)
    events = [c.continuation(old), kill, resume]
    if not cleanup:
        replies = server_writes.callbacks(events, [ERROR, "send", ERROR], [])
        replies[3]["reply"] = ok(cursorsKilled=[old])
        c.stream("change_stream_next", STOP, commands=events, request=OBSERVE, attemptEvents=replies,
                 success=False, absent=("event",))
        c.token = None
        watch_failures.status(c, STATUS, 43)
        return control(c, 4, 1, ["getMore", "aggregate"], start)

    c.cursor = Ref("replacement")
    c.token = Ref("replacementPosition", Kind.TOKEN)
    events.append(c.continuation(Bind(c.cursor.name, Kind.LIVE_CURSOR)))
    replies = server_writes.callbacks(events, [ERROR, ERROR, "send", "send"], [])
    event = stream_positions.inserted(c, doc, Kind.TOKEN)
    cursor = {"id": c.cursor, "ns": c.ns}
    replies[5]["reply"] = ok(cursor=Contains({**cursor, "firstBatch": [], "postBatchResumeToken": Kind.TOKEN}))
    replies[7]["reply"] = ok(cursor=Contains({**cursor, "nextBatch": [event] if pending else [],
                                             "postBatchResumeToken": Bind(c.token.name, Kind.TOKEN)}))
    if pending:
        c.stream("change_stream_next", CLEANUP, commands=events, request=OBSERVE, attemptEvents=replies, event=event)
    else:
        c.stream("change_stream_next", CLEANUP, commands=events, request=OBSERVE, attemptEvents=replies,
                 success=False, absent=("event",))
    c.status()
    c.check_token()
    return control(c, 8, 0, ["getMore", "killCursors"], start)


def histories():
    yield opening()
    yield continuation(cleanup=False)
    # Leave the intentionally unkillable cursor on the disposable test member
    # only until the end of this selection.
    yield continuation(cleanup=True)
