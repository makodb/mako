"""Interrupt only the owned data member of a partitioned collection."""

from dataclasses import dataclass, replace

from . import owners, partitions, replica, router_options, routing
from .model import Model
from .terms import Contains, History, Long, Step, fail, ok


@dataclass(frozen=True)
class StopData(Step):
    """Interrupt the one private data process before this routed command."""


@dataclass(frozen=True)
class RestoreData(owners.DataStep):
    """Open the same data member before waiting for it to become primary."""


def unavailable(m, predicate):
    request = {"find": m.collection, "filter": predicate, "$db": m.database}
    result = replace(fail(), absent=("cursor",))
    m.steps.append(Step((*routing.WIRE, "outage.required"), request, result))


def full(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    m.steps[-1] = router_options.complete(m.steps[-1], True)


def loss(*, restore=False):
    name = "partition_rejoin" if restore else "partition_loss"
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)
    full(m)
    m.steps.append(owners.DataStep((*routing.WIRE, "storage.flush", "outage.flush"),
                                   {"fsync": 1, "$db": "admin"}, ok()))
    local = {"_id": 20}
    m.issue({"find": m.collection, "filter": local})
    first = m.steps.pop()
    m.steps.append(StopData((*first.rules, "outage.available"), first.request, first.expect))
    m.issue({"update": m.collection, "updates": [{"q": local, "u": {"$inc": {"rank": 10}}}]})
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, "outage.available"))
    unavailable(m, {"_id": 0})
    unavailable(m, {})
    rows = [d for key, d in sorted(m.state.data.items()) if intervals.owner(key) == routing.SHARD]
    request = {"find": m.collection, "allowPartialResults": True, "sort": {"_id": 1}, "$db": m.database}
    expected = ok(cursor=Contains({"id": Long(0), "ns": m.database + "." + m.collection,
                                   "firstBatch": rows, "partialResultsReturned": True}))
    m.steps.append(Step((*routing.WIRE, "outage.partial"), request, expected))
    if restore:
        hello = owners.primary()[1]
        m.steps.append(RestoreData((*hello.rules, "outage.restore"), hello.request, hello.expect,
                                  pending=hello.pending))
        start = len(m.steps)
        m.issue({"find": m.collection, "filter": {"_id": 0}})
        full(m)
        partitions.catalog(m, intervals)
        partitions.resident(m, intervals)
        m.steps[start:] = [replace(s, rules=(*s.rules, "outage.restore")) for s in m.steps[start:]]
    return History(name, m.finish().steps, replica.SHARDS)
