"""Resolve collection find and the optional single-result shape to C cursor calls."""

from dataclasses import replace

from . import reads
from .client import Client, event
from .crud_pairs import Pair
from .histories import seed
from .terms import Contains, Kind, Long, require

ORDER = {"_id": 1}
SAMPLES = {"allowDiskUse": True, "allowPartialResults": True, "batchSize": 2,
           "collation": {"locale": "simple"}, "comment": {"case": 8}, "cursorType": "NON_TAILABLE",
           "hint": "_id_", "limit": 2, "max": {"_id": 4}, "maxAwaitTimeMS": 23, "maxScan": 3,
           "maxTimeMS": 0, "min": {"_id": 3}, "noCursorTimeout": True, "oplogReplay": True,
           "projection": {"v": 1}, "returnKey": True, "showRecordId": True, "skip": 1,
           "snapshot": True, "sort": {"_id": -1}, "let": {"floor": 3}}
OMIT = {"batchSize", "cursorType", "limit", "noCursorTimeout"}
DROPPED = {"snapshot", "maxScan"}
LOCAL = {"comment", "tailable", "awaitData", "noCursorTimeout", "allowPartialResults", "oplogReplay",
         "maxAwaitTimeMS"}


def compile_call(name, binding, args):
    first = binding["operation"] == "findOne"
    c = Client(name)
    c.insert(seed(), many=True)
    opts = dict(args)
    selector = opts.pop("filter")
    if "cursorType" in opts:
        require(opts.pop("cursorType") == "NON_TAILABLE", "ordinary cursor only")
        opts.update(tailable=False, awaitData=False)
    if first:
        require(not OMIT.intersection(args), "findOne implicit limit")
        opts.update(limit=1, singleBatch=True)
    # The await deadline is local and has no effect on a non-tailable cursor.
    command = {"find": c.collection, "filter": selector, **{k: v for k, v in opts.items() if k != "maxAwaitTimeMS"}}
    absent = tuple(sorted((SAMPLES.keys() | {"tailable", "awaitData", "singleBatch"}) - command.keys()))
    commands = [command]
    error = {}
    if DROPPED.intersection(opts):
        rows = []
        error = {"error": Contains({"domain": "server", "code": 40415, "message": Kind.NONEMPTY})}
    else:
        query = {k: v for k, v in command.items() if k not in LOCAL}
        rows = reads.select(list(c.data.values()), query, set(), c.catalog.indexes, identifiers={})
        require(rows is not None, "bounded read result")
        size = opts.get("batchSize")
        if size:
            require(not first and len(rows) % size, "underfilled final batch")
            for _ in range(size, len(rows), size):
                get = {"getMore": Kind.LIVE_CURSOR, "collection": c.collection, "batchSize": Long(size)}
                if "comment" in opts:
                    get.update(comment=opts["comment"])
                commands.append(get)
    c.call("find_with_opts", {"filter": selector, "opts": opts}, (), commands, absent=absent,
           success=not error, rows=rows, **error)
    if len(commands) > 1:
        call = c.calls[-1]
        events = [call.expect.fields["events"][0]]
        for command in commands[1:]:
            omitted = tuple(k for k in ("maxTimeMS", "maxAwaitTimeMS", "comment") if k not in command)
            events.append(event(command, omitted))
        result = replace(call.expect, fields={**call.expect.fields, "events": events})
        c.calls[-1] = replace(call, expect=result)
    return c.finish(), len(c.calls) - 1


def pairs():
    for method in ("find", "findOne"):
        for key, value in SAMPLES.items():
            if method == "findOne" and key in OMIT:
                continue
            if key == "sort":
                base = {"filter": {"_id": 2}}
            else:
                base = {"filter": {}, "sort": ORDER}
            if key in ("min", "max", "returnKey"):
                base.update(hint="_id_")
            if method == "find" and key in ("comment", "maxAwaitTimeMS"):
                base.update(batchSize=2)
            rule = ("legacy" if key in DROPPED or key == "oplogReplay" else
                    "cursor" if key in ("cursorType", "maxAwaitTimeMS", "batchSize", "comment") else "read")
            yield Pair("Collection." + method, key, value, base, compile_call, "client.crud_" + rule)
