"""Routed command witnesses for zone registration, splitting and merging."""

from dataclasses import replace

from . import hash_values, replica, shard_fields
from .client import simple_commands
from .histories import read_all
from .placement import HASH, WIRE, Placement, cursor
from .ranges import Chunks, Zones, bounds, point
from .routing import SHARD, admin
from .terms import BsonLimit, Long, Step, fail, ok, require


def finish(p):
    p.distribution()
    read_all(p.m)
    return p.finish()


def split_hashed(label, values):
    """Predict the split point from fixed int32 key vectors before observing any reply."""
    p = Placement("bounds_" + label)
    p.m.steps.append(admin("chunk.quiesce", {"balancerStop": 1}, ok()))
    shard_fields.identify(p)
    p.shard(HASH)
    keys = sorted(hash_values.key(k) for k in values)
    require(len(keys) >= 3 and len(keys) % 2 and len(keys) == len(set(keys))
            and all(type(k) is int for k in values), "distinct odd int32 sample")
    median = keys[len(keys) // 2]
    low, cut, high = ({"code": k} for k in (BsonLimit.MIN_KEY, median, BsonLimit.MAX_KEY))

    def ranges(*edges):
        query = {"find": "chunks", "filter": {"uuid": shard_fields.CURRENT}, "sort": {"min": 1},
                 "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1}, "$db": "config"}
        docs = [{"min": a, "max": b, "shard": SHARD} for a, b in zip(edges, edges[1:])]
        p.m.steps.append(Step((*WIRE, "chunk.partition"), query, cursor(docs, "config.chunks")))

    command = {"split": p.ns, "bounds": [low, high]}
    ranges(low, high)
    p.m.steps.append(admin("chunk.empty_bounds", command, fail()))
    p.insert(*enumerate(values, 1))
    p.m.issue({"aggregate": p.c, "pipeline": [
        {"$sort": {"_id": 1}}, {"$project": {"key": {"$toHashedIndexKey": "$code"}}}], "cursor": {}})
    p.m.steps.append(admin("chunk.hash_median", command, ok()))
    ranges(low, cut, high)
    p.m.steps.append(admin("chunk.bounds", command, fail()))
    ranges(low, cut, high)
    p.m.steps.append(admin("chunk.merge", {"mergeChunks": p.ns, "bounds": [low, high]}, ok()))
    ranges(low, high)
    return finish(p)


def membership(label):
    z = Zones(label)
    z.insert((1, 4), (2, 5), (3, 10), (4, 20))
    z.listing()
    z.add("North")
    z.add("South")
    z.update(5, 10, "North")
    z.update(10, 20, "South")
    z.update(20, 30, "North")
    z.distribution()
    z.update(5, 10, None)
    z.update(20, 30, None)
    z.listing()
    z.remove("North")
    z.update(10, 20, None)
    z.remove("South")
    return finish(z)


def rejection():
    z = Zones("conflicts")
    z.add("North")
    z.add("South")
    z.update(5, 10, "Missing")
    z.update(5, 10, "North")
    for low, high, name in ((1, 6, "South"), (9, 12, "North"), (6, 9, "South"), (3, 20, "South")):
        z.update(low, high, name)
    z.update(5, 9, None)
    z.remove("North")
    z.update(6, 10, None)
    z.remove("North")
    z.remove("South")
    z.update(5, 10, None)
    z.listing()
    z.remove("North")
    z.insert((1, 7))
    return finish(z)


def splits(label, negative):
    p = Chunks(label)
    if negative:
        p.median(5)
    for cut in (0, 20, 10, 30):
        p.split(cut)
    p.insert((1, -1), (2, 0), (3, 5), (4, 10), (5, 18), (6, 20), (7, 30))
    if negative:
        p.merge(1, 20)
        p.merge(0, 19)
    p.merge(0, 20)
    if negative:
        p.merge(10, 30)
    p.split(10)
    p.merge(0, 30)
    if negative:
        p.merge(0, 20)
    return finish(p)


def histories():
    yield split_hashed("zero", [0, -1, 1, 42, -(2**31)])
    yield split_hashed("max", [42, 1, 2**31 - 1, 0, -1])
    yield membership("membership")
    yield rejection()
    yield splits("manual", True)
    p = Chunks("median")
    p.split(0)
    p.split(50)
    p.split(70)
    p.insert((1, 5), (2, 10), (3, 15), (4, 20), (5, 25), (6, 57), (7, 62))
    p.median(10)
    # The median must become an actual boundary for a subsequent merge.
    p.merge(15, 70)
    p.merge(0, 70)
    yield finish(p)

    p = Chunks("invalid")
    for options in ({}, {"find": point(1), "middle": point(5)},
                    {"middle": point(5), "bounds": bounds(0, 10)}):
        p.m.steps.append(admin("chunk.selector", {"split": p.ns, **options}, fail()))
    p.split(0)
    p.split(10)
    p.clear_invalid(0, 10, also_find=True)
    p.clear_invalid(0, 9)
    p.split(5)
    p.merge(0, 10)
    yield finish(p)

    p = Placement("chunks_hashed")
    p.shard(HASH)
    p.insert((1, 4), (2, 5), (3, 19))
    wrong = [{"code": Long(7)}, {"code": Long(13)}]
    p.m.steps.append(admin("chunk.bounds", {"split": p.ns, "bounds": wrong}, fail()))
    limits = [{"code": key} for key in (BsonLimit.MIN_KEY, BsonLimit.MAX_KEY)]
    p.m.steps.append(admin("chunk.clear_full", {"clearJumboFlag": p.ns, "bounds": limits}, ok()))
    p.distribution()
    read_all(p.m)
    p.m.steps.append(admin("chunk.clear_hashed", {"clearJumboFlag": p.ns, "find": point(4)}, fail()))
    p.m.steps.append(admin("chunk.clear_full", {"clearJumboFlag": p.ns, "bounds": limits}, ok()))
    yield finish(p)

    p = Chunks("single")
    p.insert((1, 4), (2, 5))
    p.merge_all()
    p.merge_all(4)
    yield finish(p)

    for command in ("addShardToZone", "removeShardFromZone"):
        z = Zones("scope_" + command)
        if command == "removeShardFromZone":
            z.add("South")
        request = {command: SHARD, "zone": "South", "$db": z.db}
        z.m.steps.append(Step((*WIRE, "zone.admin"), request, fail()))
        z.listing()
        yield z.finish()

    p = Chunks("scope")
    p.split(0)
    p.split(10)
    p.split(20)
    for command in ({"split": p.ns, "middle": point(5)}, {"mergeChunks": p.ns, "bounds": bounds(0, 20)}):
        p.m.steps.append(Step((*WIRE, "chunk.admin"), {**command, "$db": p.db}, fail()))
    p.merge(5, 20)
    p.merge(0, 20)
    yield finish(p)


def clients():
    for h in (membership("client"), splits("client", False)):
        plan = simple_commands(h.name, "client.ranges", h.steps)
        yield replace(plan, profile=replica.ROUTER)
