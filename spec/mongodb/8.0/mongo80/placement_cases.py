"""Shard key prerequisites, routed statistics and administrative controls."""

from dataclasses import replace

from . import replica
from .client import ComparedCall, simple_commands
from .histories import read_all
from .placement import DEFAULT_SIZE, HASH, WIRE, Placement, balancer, compliance, consistency, cursor
from .terms import Contains, History, Step, fail


def normal(label):
    p = Placement(label)
    p.shard()
    p.insert((1, 5), (2, 8), (3, 5))
    return p


def admission():
    for hashed in (False, True):
        p = Placement("hash" if hashed else "range")
        p.shard(HASH if hashed else {"code": 1}, unique=False, presplit=False)
        p.indexes()
        p.insert((1, 17), (2, 55), (3, 17))
        read_all(p.m)
        p.distribution()
        p.m.issue({"delete": p.c, "deletes": [{"q": {"code": 17}, "limit": 0}]})
        p.distribution()
        read_all(p.m)
        yield p.finish()

    p = Placement("unique")
    p.shard(unique=True)
    p.indexes()
    p.insert((1, 1), (2, 2))
    p.insert((3, 2))
    read_all(p.m)
    yield p.finish()

    for unique in (False, True):
        p = Placement("existing_unique" if unique else "existing")
        p.insert((1, 1), (2, 2))
        p.shard(unique=unique)
        p.indexes()
        read_all(p.m)
        p.index(unique=unique)
        p.shard(unique=unique)
        p.indexes()
        p.insert((3, 2))
        read_all(p.m)
        yield p.finish()

    p = Placement("nonunique")
    p.insert((1, 2), (2, 2))
    p.index()
    p.shard(unique=True)
    p.indexes()
    read_all(p.m)
    yield p.finish()

    for name, key, opts in (("hash_unique", HASH, {"unique": True}),
                            ("no_zones", HASH, {"presplit": True}),
                            ("zone_range", {"code": 1}, {"presplit": True})):
        p = Placement(name)
        p.shard(key, **opts)
        p.indexes()
        p.shard()
        p.indexes()
        p.insert((1, 4))
        read_all(p.m)
        yield p.finish()

    p = Placement("collation", collated=True)
    p.shard()
    p.shard(simple=True)
    p.indexes()
    p.insert((1, 4))
    read_all(p.m)
    yield p.finish()


def controls(label):
    p = normal(label)
    p.m.steps.append(compliance(p.ns, DEFAULT_SIZE))
    p.configure(chunkSize=256, defragmentCollection=False, enableAutoMerger=False)
    p.configure(enableAutoMerger=True)
    p.configure(chunkSize=512)
    p.configure(chunkSize=0)
    p.migrations(False)
    p.migrations(True)
    p.m.steps.append(consistency(p.ns, p.db, p.c, checkIndexes=True, cursor={"batchSize": 2}))
    read_all(p.m)
    return p


def histories():
    yield from admission()
    yield balancer()
    yield controls("sizing").finish()
    p = normal("migrations")
    p.migrations(False)
    p.distribution()
    p.migrations(True)
    p.distribution()
    read_all(p.m)
    yield p.finish()

    p = Placement("distribution")
    stages = [{"$shardedDataDistribution": {}}, {"$match": {"ns": p.ns}}]
    cmd = {"aggregate": 1, "pipeline": stages, "cursor": {}, "$db": "admin"}
    p.m.steps.append(Step((*WIRE, "placement.unsharded"), cmd, cursor([])))
    p.shard()
    p.distribution()
    p.insert((1, 4))
    p.m.steps.append(Step((*WIRE, "placement.scope"), {**cmd, "$db": p.db}, fail()))
    p.distribution()
    p.m.issue({"delete": p.c, "deletes": [{"q": {}, "limit": 0}]})
    p.distribution()
    yield p.finish()

    p = normal("balance_flag")
    p.configure(enableBalancing=False)
    p.configure(enableBalancing=True)
    read_all(p.m)
    yield p.finish()

    p = normal("metadata")
    p.m.steps.extend([consistency(p.ns, "admin"), consistency(p.ns, p.db, checkIndexes=False),
                      consistency(p.ns, p.db, p.c, checkIndexes=True, dbMetadataLockMaxTimeMS=10000,
                                  cursor={"batchSize": 10})])
    read_all(p.m)
    yield p.finish()

    p = Placement("stats")
    p.insert((1, 2), (2, 5))
    p.statistics()
    p.index()
    p.statistics(count=True)
    p.shard()
    p.statistics(count=True)
    p.indexes(stats=True)
    read_all(p.m)
    yield p.finish()

    for command, value in (("shardCollection", "route_scope.items"), ("balancerStatus", 1),
                           ("balancerStart", 1), ("balancerStop", 1)):
        args = {"key": {"code": 1}} if command == "shardCollection" else {}
        wrong = Step((*WIRE, "placement.admin"), {command: value, **args, "$db": "route_scope"}, fail())
        yield History("place_scope_" + command, (wrong,), replica.ROUTER)


def clients():
    for p in (controls("client_sizing"), normal("client_stats")):
        if p.m.name == "place_client_stats":
            p.indexes()
            p.indexes(stats=True)
            p.statistics(count=True)
            p.distribution()
            read_all(p.m)
        steps = p.finish().steps
        primary = [replace(s, review=None) if s.command == "balancerCollectionStatus" else s for s in steps]
        plan = simple_commands(p.m.name, "client.placement", primary)
        calls = []
        for call, step in zip(plan.steps, steps, strict=True):
            if call.command == "balancerCollectionStatus":
                call = replace(call, rules=(*call.rules, "client.range_size"))
                call = ComparedCall.alongside(call, "client.chunk_size", Contains({"reply": step.review.expect}))
            calls.append(call)
        yield replace(plan, steps=tuple(calls), profile=replica.ROUTER)
