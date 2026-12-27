"""Routed cursor batches when one private range owner becomes unavailable."""

from dataclasses import replace

from . import outage, owners, partitions, replica, router_options, routing
from .model import Model
from .terms import Bind, Contains, History, IfPresent, Kind, Long, OneOf, Ref, Step, fail, ok, require


SUITE = "cursor-outage"
OPEN, PARTIAL, REQUIRED, ALLOWED, LOCAL = ("outage." + x for x in (
    "cursor_open", "cursor_partial", "cursor_required", "cursor_allowed", "cursor_local"))
WAITS = frozenset((PARTIAL, REQUIRED, ALLOWED))
FIRST, SECOND = Ref("firstRouted"), Ref("secondRouted")


def batch(ns, rows, *, first=False, handle=None, partial=False):
    field = "firstBatch" if first else "nextBatch"
    cid = Bind(handle.name, Kind.LIVE_CURSOR) if handle else Long(0)
    flag = True if partial else IfPresent(False)
    return ok(cursor=Contains({"id": cid, "ns": ns, field: rows, "partialResultsReturned": flag}))


def flush(m):
    m.steps.append(owners.DataStep((*routing.WIRE, "storage.flush", "outage.flush"),
                                   {"fsync": 1, "$db": "admin"}, ok()))


def find(m, size, allow):
    return {"find": m.collection, "sort": {"_id": 1}, "batchSize": size,
            **router_options.option(allow), "$db": m.database}


def more(m, handle, size):
    return {"getMore": handle, "collection": m.collection, "batchSize": size, "$db": m.database}


def check_local(m):
    # A new targeted read on an available range must not inherit the
    # incomplete result of the previous scan.
    m.issue({"find": m.collection, "filter": {"_id": 20}})
    step = m.steps.pop()
    expected = batch(m.database + "." + m.collection, [m.state.data[20]], first=True)
    m.steps.append(replace(step, rules=(*step.rules, LOCAL),
                           request={**step.request, "allowPartialResults": True}, expect=expected))


def earlier(*, size, restore=False):
    require(type(size) is int and size in (1, 2) and type(restore) is bool, "two nonempty partial batches")
    name = f"cursor_missing_{size}" + ("_restore" if restore else "")
    m = Model(name, "items", "route_" + name)
    ns = m.database + "." + m.collection
    ranges = partitions.prepare(m, equality=True)
    local = [row for k, row in sorted(m.state.data.items()) if ranges.owner(k) == routing.SHARD]
    require(len(local) == 5, "fixed available population")
    flush(m)
    m.steps.append(outage.StopData((*routing.WIRE, PARTIAL, "cursor.open", "cursor.reply"), find(m, size, True),
                                   batch(ns, local[:size], first=True, handle=FIRST, partial=True)))
    m.steps.append(Step((*routing.WIRE, PARTIAL, "cursor.more", "cursor.open", "cursor.reply"), more(m, FIRST, 2),
                        batch(ns, local[size:size+2], handle=SECOND, partial=True)))
    m.steps.append(Step((*routing.WIRE, PARTIAL, "cursor.more", "cursor.end", "cursor.reply"), more(m, SECOND, 10),
                        batch(ns, local[size+2:], partial=True)))
    check_local(m)
    if restore:
        hello = owners.primary()[1]
        m.steps.append(outage.RestoreData((*hello.rules, "outage.restore"), hello.request, hello.expect,
                                          pending=hello.pending))
        rows = [row for _, row in sorted(m.state.data.items())]
        m.steps.append(Step((*routing.WIRE, "outage.restore", LOCAL), find(m, 20, True),
                            batch(ns, rows, first=True)))
        partitions.catalog(m, ranges)
        partitions.resident(m, ranges)
    return History(name, m.finish().steps, replica.SHARDS)


def continuations(ns, remaining, ranges, allow):
    """A router may have fetched a sorted prefix from the unavailable shard."""
    complete = batch(ns, remaining)
    if allow is not True:
        return OneOf((complete, replace(fail(), absent=("cursor",))))
    remote = [row["_id"] for row in remaining if ranges.owner(row["_id"]) == owners.SHARD]
    require(remote and remote == sorted(remote), "sorted rows from the second owner")
    # A complete buffered continuation needs no further shard request.
    # Otherwise the entire local suffix and only a prefix of the remote
    # rows may have arrived before the interruption.
    partial = []
    for n in range(len(remote)):
        missing = set(remote[n:])
        partial.append(batch(ns, [r for r in remaining if r["_id"] not in missing], partial=True))
    return OneOf((complete, *partial))


def later(*, size, allow):
    require(type(size) is int and size in (0, 1), "empty or single healthy first batch")
    mode = "default" if allow is None else "allow" if allow else "deny"
    name = f"cursor_loss_{size}_{mode}"
    m = Model(name, "items", "route_" + name)
    ns = m.database + "." + m.collection
    ranges = partitions.prepare(m, equality=True)
    rows = [row for _, row in sorted(m.state.data.items())]
    require(ranges.owner(rows[0]["_id"]) == routing.SHARD, "the first row is local")
    m.steps.append(Step((*routing.WIRE, OPEN, "cursor.open", "cursor.reply"), find(m, size, allow),
                        batch(ns, rows[:size], first=True, handle=FIRST)))
    flush(m)
    choices = continuations(ns, rows[size:], ranges, allow)
    rule = ALLOWED if allow is True else REQUIRED
    m.steps.append(outage.StopData((*routing.WIRE, rule), more(m, FIRST, 20), choices))
    check_local(m)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [earlier(size=1), earlier(size=2),
            *(later(size=n, allow=allow) for n in (0, 1) for allow in (None, False, True))]


def recovery():
    return earlier(size=1, restore=True)
