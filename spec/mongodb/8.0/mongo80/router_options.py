"""Complete reads on healthy shards and admission checks without a migration recipient."""

from dataclasses import replace

from . import replica
from .client import Call, simple_commands
from .placement import Placement
from .ranges import bounds, point
from .routing import SHARD, admin
from .routing_admin import migration, retained
from .terms import Contains, IfPresent, Kind, Long, Number, SourceReview, fail, ok, require


def option(allow):
    require(allow is None or type(allow) is bool, "explicit partial read flag")
    return {} if allow is None else {"allowPartialResults": allow}


def populated(label):
    p = Placement("partial_" + label)
    p.shard()
    p.insert((3, 10), (1, -10), (2, 0))
    return p


def complete(step, allow):
    cursor = step.expect.fields["cursor"]
    info = replace(cursor, fields={**cursor.fields, "partialResultsReturned": IfPresent(False)})
    result = replace(step.expect, fields={**step.expect.fields, "cursor": info})
    flag = option(allow) if step.command == "find" else {}
    return replace(step, rules=(*step.rules, "partial.complete"), request={**step.request, **flag}, expect=result)


def reads():
    p = populated("raw")
    for allow in (None, False, True):
        m = p.m
        handle = m.issue({"find": p.c, "sort": {"_id": 1}, "batchSize": 2})
        m.steps[-1] = complete(m.steps[-1], allow)
        m.issue({"getMore": handle, "collection": p.c, "batchSize": 2})
        m.steps[-1] = complete(m.steps[-1], allow)
    p.distribution()
    return p.finish()


def client():
    p = populated("client")
    plan = simple_commands("partial_reads", "client.partial", p.m.steps)
    calls = list(plan.steps)
    rows = sorted(p.m.state.data.values(), key=lambda row: row["_id"])
    for allow in (None, False, True):
        opts = {"batchSize": 2, "sort": {"_id": 1}, **option(allow)}
        request = {"api": "mongoc_collection_find_with_opts", "database": p.db, "collection": p.c,
                   "filter": {}, "opts": opts}
        first = {"find": p.c, "filter": {}, **opts, "batchSize": Number(2, True)}
        more = {"getMore": Kind.LIVE_CURSOR, "collection": p.c, "batchSize": Long(2)}
        omitted = ("allowPartialResults",)
        events = [{"name": "find", "database": p.db, "command": Contains(first, omitted if allow is None else ())},
                  {"name": "getMore", "database": p.db, "command": Contains(more, omitted)}]
        result = Contains({"success": True, "events": events, "rows": rows}, ("error",))
        calls.append(Call(("client.partial", "client.monitor", "client.more"), "find", request, result))
    return replace(plan, steps=tuple(calls), profile=replica.ROUTER)


def chunk_flags():
    p = migration("chunk_flags")
    for enabled in (True, False):
        cmd = {"moveChunk": p.ns, "bounds": bounds(0, 10), "to": "missing", "forceJumbo": enabled,
               "_waitForDelete": enabled, "_secondaryThrottle": enabled}
        if enabled:
            cmd["writeConcern"] = {"w": "majority"}
        p.m.steps.append(admin("migration.chunk_flags", cmd, fail()))
    return retained(p)


def range_flags():
    p = migration("range_flags")
    for enabled in (True, False):
        cmd = {"moveRange": p.ns, "min": point(0), "max": point(10), "toShard": "missing",
               "forceJumbo": enabled, "secondaryThrottle": enabled}
        if enabled:
            cmd["writeConcern"] = {"w": "majority"}
        p.m.steps.append(admin("migration.range_flags", cmd, fail()))
    return retained(p)


def valid_concern(throttle, supplied):
    require(throttle is None or type(throttle) is bool, "optional boolean throttle")
    require(type(supplied) is bool, "presence of migration concern")
    return not supplied or throttle is True


def throttle_conflict():
    p = migration("chunk_concern")
    cmd = {"moveChunk": p.ns, "find": point(4), "to": SHARD, "_secondaryThrottle": False,
           "writeConcern": {"w": 2, "wtimeout": 100}}
    require(not valid_concern(cmd["_secondaryThrottle"], "writeConcern" in cmd),
            "only an incompatible concern requires this rejection")
    no_op = admin("migration.ignored", cmd, ok())
    p.m.steps.append(replace(no_op, review=SourceReview("migration.throttle", fail())))
    return retained(p)


def histories():
    yield reads()
    yield chunk_flags()
    yield range_flags()
    yield throttle_conflict()
