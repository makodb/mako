"""Small, cross-owner and exhaustive draws through a two-shard router."""

from dataclasses import replace

from . import owners, partitions, replica, routing, shard_quantiles as layout
from .client import Call, Client, simple_commands
from .model import Model
from .operator_trials import failure, server_failure, simple_command
from .sampling_cases import draw
from .terms import Contains, History, Long, Sample, Step, ok, require


SUITE = "shard-samples"
NAME = "shard_sample_merge"
RULE = "sample.merged"
CLIENT = "client.sample_merge"


def draws():
    yield [draw(7)], 3
    yield [draw(205)], 97
    yield [draw(Long(403))], 97
    for op in ("$lt", "$gte"):
        yield [{"$match": {"_id": {op: 0}}}, draw(7)], 3
    yield [draw(19), draw(7)], 3


def member_samples(m, chunks):
    for owner in (routing.SHARD, owners.SHARD):
        population = [row for key, row in sorted(m.state.data.items()) if chunks.owner(key) == owner]
        require(len(population) == 200, "one balanced local population")
        request = {"aggregate": m.collection, "pipeline": [draw(3)], "cursor": {}, "$db": m.database}
        cursor = Contains({"ns": m.database + "." + m.collection, "id": Long(0), "firstBatch": Sample(population, 3)})
        args = ((*routing.WIRE, "sample.member"), request, ok(cursor=cursor))
        m.steps.append(owners.DataStep(*args) if owner == owners.SHARD else Step(*args, on_member=True))


def invalid(db, collection):
    request = {"aggregate": collection, "pipeline": [draw(-1)], "cursor": {}, "$db": db}
    return Step((*routing.WIRE, "sample.invalid_size"), request, failure(28747))


def history():
    m = Model(NAME, "items", "route_wire_samples")
    setup, chunks = layout.setup(m.database, m.collection)
    m.steps.extend(setup)
    partitions.catalog(m, chunks, initial=True)
    layout.issue(m, "rank.scatter", {"insert": m.collection, "documents": layout.sample("overlap")})
    layout.resident(m, chunks)
    member_samples(m, chunks)
    for stages, size in draws():
        command = {"aggregate": m.collection, "pipeline": stages, "cursor": {"batchSize": size}}
        more = layout.issue(m, RULE, command)
        while more:
            more = layout.issue(m, RULE, {"getMore": more, "collection": m.collection, "batchSize": size})
    m.steps.append(invalid(m.database, m.collection))
    partitions.catalog(m, chunks)
    layout.resident(m, chunks)
    return History(NAME, m.finish().steps, replica.SHARDS)


def client():
    c = Client(NAME)
    db = "route_client_samples"
    setup, _ = layout.setup(db, c.collection)
    calls = list(simple_commands("sample_setup", "client.rank_place", setup).steps)
    c.insert(layout.sample("overlap"), many=True)
    for stages, size in draws():
        c.aggregate(stages, batchSize=size)
    denied = invalid("contract", c.collection)
    request, started = simple_command(denied, "standalone")
    expect = server_failure(denied.expect, started)
    c.calls.append(Call(("client.monitor", "client.sample_invalid"), "aggregate", request, expect))
    c.find({}, sort={"_id": 1}, batchSize=401)
    calls.extend(owners.in_database(c.calls, db, CLIENT))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
