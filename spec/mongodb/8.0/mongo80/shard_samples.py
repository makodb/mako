"""Small, cross-owner and exhaustive draws through a two-shard router."""

from dataclasses import replace

from . import owners, partitions, replica, routing, shard_quantiles as layout
from .client import Call, Client, simple_commands
from .model import Model
from .operator_trials import failure, server_failure, simple_command
from .sample_plans import with_plan_review
from .sampling_cases import draw
from .terms import Contains, History, LocalSample, Long, Sample, SourceReview, Step, ok, require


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


def local_plans(db, collection):
    ns = db + "." + collection
    rows = layout.sample("overlap")

    def expected(size, optimized):
        local = LocalSample(ns, optimized, size)
        return ok(shards={owner: Contains({"stages": local}) for owner in (routing.SHARD, owners.SHARD)})

    for size in (1, 9, 10, 11, 15, 21):
        command = {"aggregate": collection, "pipeline": [draw(size)], "cursor": {}}
        cursor = Contains({"ns": ns, "id": Long(0), "firstBatch": Sample(rows, size)})
        yield Step((*routing.WIRE, RULE), {**command, "$db": db}, ok(cursor=cursor))
        # Each shard draws the requested number locally before the merge.
        other = SourceReview("sample.local_equal", expected(size, True)) if 20 * size == 200 else None
        request = {"explain": command, "verbosity": "queryPlanner", "$db": db}
        yield Step((*routing.WIRE, "sample.local_plan"), request, expected(size, 20 * size < 200), review=other)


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
    m.steps.extend(local_plans(m.database, m.collection))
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
    first, *remaining = owners.in_database(c.calls, db, CLIENT)
    calls.append(first)
    checks = list(local_plans(db, c.collection))
    plain = (replace(step, review=None) for step in checks)
    commands = simple_commands("local_plans", "client.sample_local_plan", plain)
    calls.extend(with_plan_review(call, step) for call, step in zip(commands.steps, checks, strict=True))
    calls.extend(remaining)
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
