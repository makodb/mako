"""Discrete small merges over four manually placed ranges and two MongoDB shards."""

from dataclasses import replace

from . import owners, partitions, placement, replica, routing
from .client import Client, simple_commands
from .model import Model
from .quantile_cases import operands
from .terms import History, Step, ok, require

SUITE = "shard-quantiles"
SAMPLES = ("overlap", "local", "remote", "empty")
BATCH = 7


def sample(case):
    require(case in SAMPLES, "known distribution")
    rows = []
    for i in range(-200, 200):
        if case == "overlap":
            value = (i + 200) % 270 + 1
        elif case == ("local" if i < 0 else "remote"):
            value = i if i < 0 else 200 - i
        else:
            value = "ignore"
        rows.append({"_id": i, "part": i % 25, "v": value})
    return rows


def setup(db, coll):
    ns = db + "." + coll
    primary, select = owners.assignment(db, routing.SHARD)
    chunks = partitions.Intervals(primary)
    steps = [select, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok()),
             routing.admin("rank.place", {"shardCollection": ns, "key": {"_id": 1}}, ok())]
    for key in (-100, 0, 100):
        chunks.split(key)
        steps.append(routing.admin("chunk.middle", {"split": ns, "middle": {"_id": key}}, ok()))
    for point in (50, 150):
        selector, accepted = chunks.move(owners.SHARD, point=point)
        require(accepted, "registered second owner")
        steps.append(routing.admin("rank.place", {"moveChunk": ns, **selector, "to": owners.SHARD,
                                                  "_waitForDelete": True}, ok()))
    return steps, chunks


def percentile(ps):
    return {"$percentile": {"p": ps, "input": "$v", "method": "approximate"}}


def global_rank():
    return [{"$group": {"_id": None, "quantiles": percentile([0.9]), "n": {"$sum": 1}}}]


def grouped():
    return [{"$group": {"_id": "$part", "n": {"$sum": 1}, **operands("$v", [0.9, 0.5, 0.1, 0.9])}},
            {"$sort": {"_id": 1}}]


def resident(m, chunks):
    for owner in (routing.SHARD, owners.SHARD):
        docs = [row for key, row in sorted(m.state.data.items()) if chunks.owner(key) == owner]
        require(len(docs) == 200, "equal membership on the two owners")
        request = {"find": m.collection, "sort": {"_id": 1}, "batchSize": 401, "$db": m.database}
        expected = placement.cursor(docs, m.database + "." + m.collection)
        args = ((*routing.WIRE, "partition.resident"), request, expected)
        m.steps.append(owners.DataStep(*args) if owner == owners.SHARD else Step(*args, on_member=True))


def issue(m, rule, body):
    handle = m.issue(body)
    step = m.steps[-1]
    m.steps[-1] = replace(step, rules=(*step.rules, rule))
    return handle


def history(case):
    name = "shard_ranks_" + case
    m = Model(name, "items", "route_" + name)
    steps, chunks = setup(m.database, m.collection)
    m.steps.extend(steps)
    partitions.catalog(m, chunks, initial=True)
    issue(m, "rank.scatter", {"insert": m.collection, "documents": sample(case)})
    resident(m, chunks)
    for pipe in (global_rank(), grouped()):
        handle = issue(m, "rank.merge", {"aggregate": m.collection, "pipeline": pipe, "cursor": {"batchSize": BATCH}})
        while handle:
            handle = issue(m, "rank.merge", {"getMore": handle, "collection": m.collection, "batchSize": BATCH})
    invalid = [{"$group": {"_id": None, "out": percentile(["$v"])}}]
    issue(m, "rank.invalid", {"aggregate": m.collection, "pipeline": invalid, "cursor": {}})
    partitions.catalog(m, chunks)
    resident(m, chunks)
    return History(name, m.finish().steps, replica.SHARDS)


def client(case):
    c = Client("shard_ranks_" + case)
    db = "route_" + c.name
    steps, _ = setup(db, c.collection)
    calls = list(simple_commands("rank_setup", "client.rank_place", steps).steps)
    c.insert(sample(case), many=True)
    c.aggregate(global_rank(), batchSize=BATCH)
    c.aggregate(grouped(), batchSize=BATCH)
    calls.extend(owners.in_database(c.calls, db, "client.rank_merge"))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))


def histories():
    return tuple(map(history, SAMPLES))


def clients():
    return tuple(map(client, SAMPLES))
