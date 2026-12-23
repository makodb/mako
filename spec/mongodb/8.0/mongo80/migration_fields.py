"""Additional 8.0 migration controls on isolated one- and two-shard clusters."""

from dataclasses import replace

from . import owners, partition_cleanup as manual, range_cases, ranges, replica, routing
from .terms import History, fail, ok, require

SUITE = "migration-fields"


def transfer(chunk, wait):
    require(type(wait) is bool and type(chunk) is bool, "explicit deletion mode")
    label = ("chunk" if chunk else "interior") + ("_sync" if wait else "_later")
    t = manual.Transfer(label, False)
    if chunk:
        t.chunk(0, manual.BLOCK if wait else manual.DEFER, alias=True)
    else:
        t.interior(wait=wait)
    t.write()
    return History(t.m.name, t.m.finish().steps, replica.SHARDS)


def destination():
    # The release declares the destination non-operational. Check that the
    # primary assignment still needs an explicit move before removal.
    plan = owners.drain()
    steps = []
    for step in plan.steps:
        if "owners.drain" in step.rules:
            step = replace(step, rules=(*step.rules, "manual.destination"),
                           request={**step.request, "destinationShard": routing.SHARD})
        steps.append(step)
    return replace(plan, name="manual_destination", steps=tuple(steps))


def merge():
    p = ranges.Chunks("search_time")
    p.insert((1, 4), (2, 5))
    base = {"mergeAllChunksOnShard": p.ns, "shard": routing.SHARD, "maxNumberOfChunksToMerge": 4}
    for value in ("1", 1, 30000):
        request = {**base, "maxTimeProcessingChunksMS": value}
        p.m.steps.append(routing.admin("manual.budget", request, fail(14) if type(value) is str else ok()))
    return range_cases.finish(p)


def paired():
    yield destination()
    for chunk in True, False:
        for wait in True, False:
            yield transfer(chunk, wait)


def histories():
    yield merge()
    yield from paired()
