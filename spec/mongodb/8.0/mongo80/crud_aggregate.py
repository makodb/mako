"""Collection and database aggregates with matched one-option controls."""

from dataclasses import replace

from .client import Call, Client, ComparedCall, event
from .crud_pairs import Pair
from .histories import seed
from .terms import Contains, Kind, Long, require

SAMPLES = {"allowDiskUse": True, "batchSize": 2, "bypassDocumentValidation": True,
           "collation": {"locale": "simple"}, "maxTimeMS": 0, "maxAwaitTimeMS": 37,
           "comment": {"stage": 8}, "hint": "_id_", "let": {"floor": 2}}
RULE = "client.crud_aggregate"
AWAIT = "client.crud_aggregate_await"
SUGGESTED = "client.crud_aggregate_deadline"


def compile_call(name, binding, args):
    database = binding["receiver"] == "Database"
    c = Client(name)
    target = Client(name + "_sink")
    opts = dict(args)
    pipeline = opts.pop("pipeline")
    stages = list(pipeline)
    if database:
        require(stages.pop(0) == {"$documents": seed()}, "inline database source")
    else:
        c.insert(seed(), many=True)
    write = "$out" in stages[-1]
    if write:
        require(stages.pop() == {"$out": "sink"} and "batchSize" not in opts, "fresh output collection")
        pipeline = [*pipeline[:-1], {"$out": target.collection}]
    require(stages == [{"$sort": {"_id": 1}}], "ordered integer keys")
    rows = sorted(seed(), key=lambda row: row["_id"])
    subject = 1 if database else c.collection
    label = "$cmd.aggregate" if database else c.collection
    cursor = {"batchSize": opts["batchSize"]} if "batchSize" in opts else {}
    command = {"aggregate": subject, "pipeline": pipeline, "cursor": cursor,
               **{k: v for k, v in opts.items() if k not in ("batchSize", "maxAwaitTimeMS")}}
    events = [event(command, tuple(sorted(SAMPLES.keys() - command.keys())))]
    if size := cursor.get("batchSize"):
        for _ in range(size, len(rows), size):
            more = {"getMore": Kind.LIVE_CURSOR, "collection": label, "batchSize": Long(size)}
            if "comment" in opts:
                more["comment"] = opts["comment"]
            events.append(event(more, tuple(k for k in ("maxAwaitTimeMS", "maxTimeMS", "comment") if k not in more)))
    api = "mongoc_database_aggregate" if database else "mongoc_collection_aggregate"
    req = {"api": api, "collection": "unused" if database else c.collection, "pipeline": pipeline, "opts": opts}
    result = Contains({"success": True, "events": events, "rows": [] if write else rows}, ("error",))
    call = Call(("client.monitor",), "aggregate", req, result)
    if "maxAwaitTimeMS" in opts:
        # Compare the CRUD recommendation even on non-tailable cursors.
        require(len(events) > 1, "observe an aggregate continuation")
        other = [events[0]]
        for e in events[1:]:
            cmd = {**e["command"].fields, "maxTimeMS": Long(opts["maxAwaitTimeMS"])}
            other.append(event(cmd, ("maxAwaitTimeMS", "comment")))
        check = replace(result, fields={**result.fields, "events": other})
        call = ComparedCall.alongside(call, SUGGESTED, check)
    index = len(c.calls)
    c.calls.append(call)
    if write:
        target.data = {r["_id"]: r for r in rows}
        target.find({}, sort={"_id": 1})
        c.calls.extend(target.calls)
    return c.finish(), index


def pairs():
    for receiver in ("Collection", "Database"):
        database = receiver == "Database"
        for key, value in SAMPLES.items():
            pipeline = [{"$documents": seed()}] if database else []
            pipeline.append({"$sort": {"_id": 1}})
            if key == "bypassDocumentValidation":
                pipeline.append({"$out": "sink"})
            if key == "hint" and database:
                value = {"$natural": 1}
            base = {"pipeline": pipeline}
            if key in ("comment", "maxAwaitTimeMS"):
                base["batchSize"] = 2
            yield Pair(receiver + ".aggregate", key, value, base, compile_call,
                       AWAIT if key == "maxAwaitTimeMS" else RULE)
