"""Additional 8.0 migration controls on isolated one- and two-shard clusters."""

from dataclasses import replace

from . import interval_moves, jumbo, owners, partition_cleanup as manual, partition_moves, partitions
from . import placement, range_cases, ranges, replica, routing
from .declared_catalog import rejected
from .option_pairs import rejection
from .terms import Bag, BsonLimit, History, IfPresent, Kind, OneOf, Ref, SourceReview, Step, fail, ok, require

SUITE = "migration-fields"
AGREEMENT = "rangeOwnership"
EFFECT = "manual.range_split"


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
    db, = {s.request["movePrimary"] for s in plan.steps if s.command == "movePrimary"}
    steps = []
    for step in plan.steps:
        if "owners.drain" in step.rules:
            step = replace(step, rules=(*step.rules, "manual.destination"),
                           request={**step.request, "destinationShard": routing.SHARD})
            members = Bag([replace(row, fields={**row.fields, "draining": IfPresent(False)})
                           for row in owners.registered().members])
            name = {**step.request, "destinationShard": ""}
            for bad in (Step((*routing.WIRE, "migration.shard_name"), name, fail()),
                        rejected(step, "destinationShard", "declaration.migration_destination")):
                steps.extend((bad, routing.admin("declaration.migration_destination", {"listShards": 1},
                                                ok(shards=members)), owners.primary_row(db, owners.SHARD)))
        if step.command == "movePrimary":
            name = {**step.request, "to": ""}
            steps.extend((Step((*routing.WIRE, "migration.shard_name"), name, fail()),
                          owners.primary_row(db, owners.SHARD)))
            steps.extend((rejection(routing.WIRE, step.request, "to", "declaration.migration_destination"),
                          owners.primary_row(db, owners.SHARD)))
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


def oversized(chunk, force, marked):
    # Place sixteen 256 KiB values under one unsplittable key, in a
    # collection with an explicit one MiB migration size.
    require(type(chunk) is bool and type(force) is bool and type(marked) is bool,
            "boolean migration controls")
    label = "chunk" if chunk else "range"
    name = f"oversized_{label}_{int(force)}_{int(marked)}"
    m, ns = jumbo.setup(name)
    m.issue({"insert": m.collection, "documents": jumbo.data()}, sequence="documents")
    m.steps.append(jumbo.observe(False))
    if marked:
        m.steps.extend((routing.admin("balance.toggle", {"balancerStart": 1}, ok()),
                        jumbo.observe(True, wait=True), routing.admin("chunk.quiesce", {"balancerStop": 1}, ok()),
                        jumbo.observe(True)))
    low, high = ranges.bounds(jumbo.KEY, jumbo.KEY + 1)
    if chunk:
        request = {"moveChunk": ns, "find": low, "to": owners.SHARD, "_waitForDelete": True}
    else:
        request = {"moveRange": ns, "min": low, "max": high, "toShard": owners.SHARD, "waitForDelete": True}
    request["forceJumbo"] = force
    m.steps.append(routing.admin("manual.oversized", request, ok() if force else fail()))
    # The migration can change the marker. Check only ownership and both
    # physical copies after requesting synchronous donor deletion.
    owner = owners.SHARD if force else routing.SHARD
    query = {"find": "chunks", "filter": {"uuid": jumbo.UUID, "min.code": jumbo.KEY},
             "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1}, "$db": "config"}
    rule = (*routing.WIRE, "manual.residency")
    row = {"min": low, "max": high, "shard": owner}
    m.steps.append(Step(rule, query, placement.cursor([row], "config.chunks")))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    read = m.steps[-1]
    m.steps[-1] = replace(read, rules=(*read.rules, "manual.residency"))
    empty = placement.cursor([], ns)
    m.steps.append(replace(read, rules=rule, expect=empty if force else read.expect, on_member=True))
    m.steps.append(owners.DataStep(rule, read.request, read.expect if force else empty))
    return History(name, m.finish().steps, replica.SHARDS)


def failed_ack(t, low, high):
    # Acknowledgment is distinct from the effect of a migration.
    # Check the same ownership decision at all three observation sites.
    require(t.map.cuts == [0, 20] and set(t.map.shards) == {routing.SHARD}, "three donor chunks")

    def boundaries(cuts, changed=False):
        bounds = [BsonLimit.MIN_KEY, *cuts, BsonLimit.MAX_KEY]
        rows = [{"min": {"_id": lo}, "max": {"_id": hi},
                 "shard": owners.SHARD if changed and (lo, hi) == (low, high) else routing.SHARD}
                for lo, hi in zip(bounds, bounds[1:])]
        return placement.cursor(rows, "config.chunks")

    original = boundaries(t.map.cuts)
    cuts = sorted(set([*t.map.cuts, low, high]))
    retained = original
    if cuts != t.map.cuts:
        options = (original.fields["cursor"], boundaries(cuts).fields["cursor"])
        retained = ok(cursor=OneOf(options))
    moved = boundaries(cuts, True)
    key = Ref("partitionId", Kind.UUID)
    query = {"find": "chunks", "filter": {"uuid": key}, "sort": {"min._id": 1},
             "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1}, "$db": "config"}
    t.m.steps.append(Step((*routing.WIRE, EFFECT), query, OneOf((retained, moved), agreement=AGREEMENT),
                          review=SourceReview("manual.range_atomic", original)))
    partitions.resident(t.m, t.map)
    for index, owner in ((-2, routing.SHARD), (-1, owners.SHARD)):
        step = t.m.steps[index]
        docs = [d for k, d in sorted(t.m.state.data.items()) if (low <= k < high) == (owner == owners.SHARD)]
        other = placement.cursor(docs, t.ns)
        outcomes = OneOf((step.expect, other), agreement=AGREEMENT)
        t.m.steps[index] = replace(step, expect=outcomes, rules=(*step.rules, EFFECT),
                                   review=SourceReview("manual.range_atomic", step.expect))
    partitions.issue(t.m, {"find": t.m.collection, "sort": {"_id": 1}}, merge=True)


def throttled(throttle, w, *, aligned=False):
    require(type(throttle) is bool and type(w) is int and w in (1, 2)
            and (throttle or w == 1), "single-voter acknowledgment probe")
    require(type(aligned) is bool and (not aligned or w == 2), "exact bounds control")
    name = f"range_ack_{int(throttle)}_{w}" + ("_aligned" if aligned else "")
    t = partition_moves.Transfer("right", name=name, distribute=False)
    low, high = (0, 20) if aligned else (1, 11)
    request = {"moveRange": t.ns, "min": {"_id": low}, "max": {"_id": high}, "toShard": owners.SHARD,
               "secondaryThrottle": throttle, "waitForDelete": True, "forceJumbo": False}
    if throttle:
        request["writeConcern"] = {"w": w, "wtimeout": 3000}
    rejection = replace(fail(100), absent=("writeConcernError",))
    t.m.steps.append(routing.admin("manual.range_ack", request, rejection if w == 2 else ok()))
    if w == 2:
        failed_ack(t, low, high)
    else:
        interval_moves.selection(t.map, low, high)
        partitions.catalog(t.m, t.map)
        partitions.resident(t.m, t.map)
        partitions.issue(t.m, {"find": t.m.collection, "sort": {"_id": 1}}, merge=True)
    return History(t.m.name, t.m.finish().steps, replica.SHARDS)


def paired():
    yield destination()
    for chunk in True, False:
        for wait in True, False:
            yield transfer(chunk, wait)
        for force in False, True:
            for marked in False, True:
                yield oversized(chunk, force, marked)
    for throttle, w in ((False, 1), (True, 1), (True, 2)):
        yield throttled(throttle, w)
    yield throttled(True, 2, aligned=True)


def histories():
    yield merge()
    yield from paired()
