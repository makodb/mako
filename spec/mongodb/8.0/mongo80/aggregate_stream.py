"""Use the ordinary aggregate API to read a change stream on an 8.0 replica set."""

from dataclasses import replace

from . import stable_client, streams
from .client import Call, event
from .cursor_client import ExplicitCursor
from .terms import Bind, Contains, Kind, Long, Ref, require, same_pattern


SUITE = "aggregate-stream"
PREFIX = "driver-ordinary_stream_"
OPEN = "client.aggregate_stream_open"
READ = "client.aggregate_stream_read"
CLOSE = "client.aggregate_stream_close"


def history(filtered):
    require(type(filtered) is bool, "known ordinary stream pipeline")
    c = ExplicitCursor("ordinary_stream_" + ("match" if filtered else "plain"))
    c.insert([{"_id": 0}])
    pipeline = [{"$changeStream": {}}]
    if filtered:
        pipeline.append({"$match": {"fullDocument.accept": True}})
    args = {"collection": c.collection, "pipeline": pipeline, "opts": {}, "keepCursor": True}
    c.record("collection_aggregate", OPEN, {"success": True}, args=args)
    c.record("cursor_get_id", "client.cursor_id", {"id": Long(0)})
    session = Ref("reader", Kind.UUID4)
    first = event({"aggregate": c.collection, "pipeline": pipeline, "cursor": {},
                   "lsid": {"id": Bind(session.name, session.kind)}})
    more = {"collection": c.collection, "lsid": {"id": session}}
    initial = event({"getMore": Bind(c.cursor.name, Kind.LIVE_CURSOR), **more})
    fields = {"events": [first, initial], "advanced": False}
    c.calls.append(Call((OPEN, "client.monitor"), "aggregate", {"api": "mongoc_cursor_next"},
                        Contains(fields, ("error", "row"))))
    c.record("cursor_get_id", "client.cursor_id", {"id": c.cursor})
    c.record("cursor_more", "client.cursor_more", {"more": True})
    c.record("cursor_error", "client.cursor_error", {"failed": False}, absent=("message",))
    data = {"_id": 2, "accept": True}
    c.insert(([{"_id": 1, "accept": False}] if filtered else []) + [data], many=filtered)
    ns = {"db": "contract", "coll": c.collection}
    row = streams.event(streams.Change("insert", 2, None, data), ns, Kind.TOKEN, Kind.LOGICAL_TIME)
    c.record("cursor_next", READ, {"advanced": True, "row": Bind("seenEvent", row)},
             started=event({"getMore": c.cursor, **more}))
    c.record("cursor_current", "client.cursor_current", {"row": Ref("seenEvent")})
    c.record("cursor_get_id", "client.cursor_id", {"id": c.cursor})
    c.record("cursor_destroy", CLOSE, {},
             started=event({"killCursors": c.collection, "cursors": [c.cursor], "lsid": {"id": session}}))
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica")


def histories():
    return list(stable_client.ordinary(history(filtered) for filtered in (False, True)))


def registered(plan):
    return plan.name.startswith(PREFIX) and any(same_pattern(p, plan) for p in histories())
