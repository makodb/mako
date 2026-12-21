"""A completed move imposes no row or byte budget on later routed queries."""

from dataclasses import replace

from . import owners, partitions, replica, routing
from .client import Client, simple_commands
from .model import Model
from .terms import History, RepeatedText, ok


def grow(remote, large):
    sign = 1 if remote else -1
    n = 5 if large else 281
    result = [partitions.row(sign * i) for i in range(100, 100 + n)]
    if large:
        for i, row in enumerate(result):
            row["payload"] = RepeatedText("abcde"[i], 1024 * 1024)
    return result


def issue(m, request, sequence=None):
    cursor = m.issue(request, sequence=sequence)
    step = m.steps[-1]
    m.steps[-1] = replace(step, rules=(*step.rules, "partition.growth"))
    return cursor


def query(m, batch, **options):
    cursor = issue(m, {"find": m.collection, **options, "batchSize": batch})
    while cursor is not None:
        cursor = issue(m, {"getMore": cursor, "collection": m.collection, "batchSize": batch})


def history(large, remote):
    name = "grow_" + ("bytes" if large else "count") + ("_east" if remote else "_config")
    m = Model(name, "items", "route_" + name)
    owners_map = partitions.prepare(m, equality=False, upper=1000)
    for side in (remote, not remote):
        rows = grow(side, large)
        issue(m, {"insert": m.collection, "documents": rows}, "documents")
        query(m, 2, filter={"_id": rows[-1]["_id"]})
        query(m, 71, projection={"rank": 1}, sort={"_id": 1})
    query(m, 5 if large else 83, projection={"_id": 1}, sort={"rank": -1, "_id": 1},
          skip=3 if large else 17, limit=13 if large else 524)
    query(m, 9, filter={"_id": {"$gte": -104, "$lte": 104}},
          sort={"_id": -1}, projection={"label": 1})
    partitions.catalog(m, owners_map)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [history(large, remote) for large in (False, True) for remote in (False, True)]


def client():
    c = Client("grown_client")
    db = "route_" + c.name
    ns = db + "." + c.collection
    _, select = owners.assignment(db, routing.SHARD)
    calls = list(simple_commands("select", "client.owners_assign", [select]).steps)
    c.insert([partitions.row(k) for k in (-1, 0, 1, 1000)], many=True)
    calls.extend(owners.in_database(c.calls, db))
    c.calls.clear()
    commands = [{"balancerStop": 1}, {"shardCollection": ns, "key": {"_id": 1}},
                {"split": ns, "middle": {"_id": 1000}}, {"split": ns, "middle": {"_id": 0}},
                {"moveChunk": ns, "bounds": [{"_id": 0}, {"_id": 1000}], "to": owners.SHARD,
                 "_waitForDelete": True}]
    setup = [routing.admin("client.partition", cmd, ok()) for cmd in commands]
    calls.extend(simple_commands("split", "client.partition", setup).steps)
    for side in (True, False):
        c.insert(grow(side, False), many=True)
    c.find({}, sort={"rank": 1, "_id": -1}, projection={"rank": 1}, batchSize=61)
    merged = c.calls[-1]
    c.calls[-1] = replace(merged, rules=(*merged.rules, "client.partition_growth"))
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
