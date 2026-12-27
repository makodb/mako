"""Manual range selection within one populated chunk below the size threshold."""

from dataclasses import replace

from . import owners, partitions, replica, routing
from .client import Client, simple_commands
from .model import Model
from .terms import History, ok, require
from .placement import cursor


EXAMPLES = ((0, 100), (10, 30), (0, 20), (40, 100),
            (0, None), (10, None), (None, 100), (None, 10))


def selection(chunks, low, high):
    require(low is not None or high is not None, "one or both endpoints required")
    require(all(v is None or type(v) is int for v in (low, high)), "integer endpoints")
    # A maximum on an existing cut selects the interval to its left.
    i = chunks.index(low) if low is not None else sum(c < high for c in chunks.cuts)
    require(0 < i < len(chunks.cuts), "bounded initial range")
    a, b = chunks.cuts[i-1:i+1]
    lower = a if low is None else low
    upper = b if high is None else high
    require(a <= lower < upper <= b and chunks.shards[i] == routing.SHARD,
            "one populated donor interval")
    for cut in (lower, upper):
        if cut not in (a, b):
            chunks.split(cut)
    chunks.move(owners.SHARD, bounds=(lower, upper))
    return lower, upper


def seed():
    return [partitions.row(k) for k in (0, 1, 9, 10, 11, 19, 20, 21, 29, 30, 31, 39, 40, 41, 99, 100, 103, -4, -1)]


def split(ns):
    yield routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())
    yield routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok())
    for cut in (0, 100):
        yield routing.admin("chunk.middle", {"split": ns, "middle": {"_id": cut}}, ok())


def command(ns, low, high):
    args = {"moveRange": ns, "toShard": owners.SHARD}
    if low is not None:
        args["min"] = {"_id": low}
    if high is not None:
        args["max"] = {"_id": high}
    rule = "interval.high" if low is None else "interval.low" if high is None else "interval.both"
    return routing.admin(rule, args, ok())


def observe(m, intervals):
    docs = [d for key, d in sorted(m.state.data.items()) if intervals.owner(key) == owners.SHARD]
    request = {"find": m.collection, "sort": {"_id": 1}, "$db": m.database}
    result = cursor(docs, m.database + "." + m.collection)
    m.steps.append(owners.DataStep((*routing.WIRE, "interval.rows"), request, result))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, "interval.rows"))


def example(low, high):
    require((low, high) in EXAMPLES, "published small interval example")
    name = f"interval_{low}_{high}".lower()
    m = Model(name, "docs", "route_" + name)
    ns = m.database + "." + m.collection
    primary, assign = owners.assignment(m.database, routing.SHARD)
    m.steps.append(assign)
    m.issue({"insert": m.collection, "documents": seed()})
    m.steps.extend(split(ns))
    chunks = partitions.Intervals(primary)
    chunks.split(0)
    chunks.split(100)
    partitions.catalog(m, chunks, initial=True)
    lower, upper = selection(chunks, low, high)
    m.steps.append(command(ns, low, high))
    partitions.catalog(m, chunks)
    observe(m, chunks)
    for key in (lower, upper):
        m.issue({"update": m.collection, "updates": [{"q": {"_id": key}, "u": {"$inc": {"rank": 12}}}]})
        m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, "interval.rows"))
    observe(m, chunks)
    return History(m.name, m.finish().steps, replica.SHARDS)


def client():
    c = Client("interval_client")
    db = "route_" + c.name
    ns = db + "." + c.collection
    _, select = owners.assignment(db, routing.SHARD)
    calls = list(simple_commands("select", "client.owners_assign", [select]).steps)
    c.insert(seed(), many=True)
    calls.extend(owners.in_database(c.calls, db))
    c.calls.clear()
    calls.extend(simple_commands("setup", "client.partition", split(ns)).steps)
    calls.extend(simple_commands("move", "client.interval", [command(ns, 10, 30)]).steps)
    c.find({}, sort={"_id": 1}, batchSize=7)
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))


def histories():
    return [example(*bounds) for bounds in EXAMPLES]
