"""Observe the cached position before consuming a nonempty change-stream firstBatch."""

from . import stable_client, stream_positions
from .stream_client import WatchClient
from .streams import Change, event
from .terms import Bind, Kind, Long, Ref, same_pattern

PREFIX = "driver-stream_initial_"
REOPEN = "client.stream_initial_open"
BEFORE = "client.stream_initial_token"
REPLAY = "client.stream_initial_replay"
RULES = (REOPEN, BEFORE, REPLAY)
OPTIONS = ("startAfter", "resumeAfter", "startAtOperationTime")
MARK = Ref("previousEvent", Kind.TOKEN)
TIME = Ref("previousTime", Kind.LOGICAL_TIME)


def previous(c):
    c.watch()
    first = {"_id": 1}
    c.insert([first])
    ns = {"db": "contract", "coll": c.collection}
    c.receive(event(Change("insert", 1, None, first), ns, Bind(MARK.name, MARK.kind), Bind(TIME.name, TIME.kind)))
    close = {"killCursors": c.collection, "cursors": [c.cursor], "lsid": {"id": c.lsid}}
    c.stream("change_stream_destroy", "client.stream_close", commands=[c.command(close)])
    c.opened = False
    return first


def history(option):
    c = WatchClient("initial_" + option)
    first = previous(c)
    docs = [{"_id": 2}, {"_id": 3}]
    c.insert(docs, many=True)
    timed = option == "startAtOperationTime"
    expected = [first, *docs] if timed else docs

    c.lsid, c.cursor = Ref("newSession"), Ref("newCursor")
    stage = {option: TIME if timed else MARK}
    opts = {**stage, "batchSize": 3, "maxAwaitTimeMS": Long(250)}
    request = {"collection": c.collection, "pipeline": [], "opts": opts, "observeStream": True}
    cmd = {"aggregate": c.collection, "pipeline": [{"$changeStream": stage}],
           "cursor": {"batchSize": 3}, "lsid": {"id": Bind(c.lsid.name, Kind.UUID4)}}
    c.stream("collection_watch", REOPEN, request=request,
             commands=[c.command(cmd, ("maxAwaitTimeMS", "maxTimeMS"))],
             batches=c.batch(Bind(c.cursor.name, Kind.LIVE_CURSOR), len(expected), opening=True))
    c.opened = True
    c.status()
    c.stream("change_stream_get_resume_token", BEFORE, token=None if timed else MARK)
    for i, doc in enumerate(expected):
        last = i + 1 == len(expected)
        name = "opened" + str(i)
        if timed and not i:
            ns = {"db": "contract", "coll": c.collection}
            change = event(Change("insert", 1, None, doc), ns, MARK, TIME)
            token = MARK
        else:
            token = c.token if last else Ref(name, Kind.TOKEN)
            change = stream_positions.inserted(c, doc, Kind.TOKEN if last else Bind(name, Kind.TOKEN, fresh=True))
        c.stream("change_stream_next", REPLAY, event=change)
        c.status()
        c.stream("change_stream_get_resume_token", REPLAY, token=token)
    return c.finish()


def histories():
    yield from stable_client.ordinary(history(option) for option in OPTIONS)


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
