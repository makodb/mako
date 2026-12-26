"""Open from earlier positions and forward competing positions to the server."""

from . import stable_client, stream_deferred, stream_positions
from .stream_client import WatchClient
from .streams import Change, event
from .terms import Bind, Kind, Long, Ref, require, same_pattern

PREFIX = "driver-stream_initial_"
REOPEN = "client.stream_initial_open"
BEFORE = "client.stream_initial_token"
REPLAY = "client.stream_initial_replay"
FORWARD = "client.stream_conflict_options"
REJECT = "client.stream_conflict_reply"
RULES = (REOPEN, BEFORE, REPLAY, FORWARD, REJECT)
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


def conflict(scope, positions):
    require(scope in stream_deferred.SCOPES and type(positions) is tuple
            and len(positions) in (2, 3) and len(set(positions)) == len(positions)
            and set(positions).issubset(OPTIONS), "distinct initial positions on one watch")
    suffix = "".join(str(OPTIONS.index(key)) for key in positions)
    c = WatchClient("initial_conflict_" + scope + "_" + suffix)
    previous(c)
    c.lsid = Ref("newSession")
    c.token = None
    index = len(c.calls)
    c.watch(scope=scope, invalid=True)
    stage = {key: TIME if key == "startAtOperationTime" else MARK for key in positions}
    stream_deferred.opening(c, index, FORWARD, stage=stage)
    # The release tests specify codes for pairs, without defining precedence
    # when every option is supplied. Keep the reported code for that case.
    code = None
    if len(positions) == 2:
        code = 40674 if "startAtOperationTime" in stage else 50865
    stream_deferred.rejected(c, code, rule=REJECT)
    return c.finish()


def conflicts():
    positions = [(a, b) for a in OPTIONS for b in OPTIONS if a != b] + [OPTIONS]
    return stable_client.ordinary(conflict(scope, pair)
                                  for scope in stream_deferred.SCOPES for pair in positions)


def histories():
    yield from stable_client.ordinary(history(option) for option in OPTIONS)


def registered(plan):
    available = conflicts() if plan.name.startswith(PREFIX + "conflict_") else histories()
    return any(p.name == plan.name and same_pattern(plan, p) for p in available)
