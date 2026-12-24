"""Physical key frequencies and logical ownership during deferred range deletion."""

from dataclasses import replace
from itertools import product

from . import analysis_command, dedicated_auto, owners, partition_distribution as stats
from . import metadata_cluster, metadata_indexes, partitions, placement, replica, routing
from .model import Model
from .statistics import octets
from .terms import Bag, Bind, Contains, History, IfPresent, Kind, Long, Number, Ref, Step, WithinDelay, ok, require


SHARDS = (routing.SHARD, owners.SHARD)
KEYS = (-10, -5, 0, 5, 10)
SECONDS = 900


def direct(shard, command, expect):
    require(shard in SHARDS, "one private shard")
    step = routing.admin("orphan.interval", command, expect, member=shard == routing.SHARD)
    return step if step.on_member else owners.DataStep(**vars(step))


def assess(namespace, live, copies):
    """Each retained copy contributes one physical occurrence, never a new distinct value."""
    require(tuple(sorted(live)) == KEYS and set(copies) == set(SHARDS), "known population and donors")
    retained = [d for rows in copies.values() for d in rows]
    require(len({d["_id"] for d in retained}) == len(retained)
            and all(live.get(d["_id"]) == d for d in retained), "one unchanged copy per migrated identifier")
    physical = [*live.values(), *retained]
    step = analysis_command.command(namespace, "code", physical, readWriteDistribution=False)
    metrics = step.expect.fields["keyCharacteristics"]
    rules = tuple(r for r in step.rules if r != "analysis.count") + ("orphan.metrics",)
    # The release test requires the warning in the two-donor case.
    # It does not say that one donor suffices, or specify a literal message.
    note = IfPresent(Kind.NONEMPTY)
    if all(copies.values()):
        rules += ("orphan.note",)
        note = Kind.NONEMPTY
    metrics = replace(metrics, fields={**metrics.fields, "numOrphanDocs": Long(len(retained)), "note": note})
    return replace(step, rules=rules, expect=replace(step.expect, fields={**step.expect.fields,
                                                                        "keyCharacteristics": metrics}))


def history(first, wait_left, wait_right):
    require(first in SHARDS and type(wait_left) is type(wait_right) is bool, "two deletion decisions")
    other, = (s for s in SHARDS if s != first)
    name = f"analyze_orphans_{first}_{int(wait_left)}{int(wait_right)}"
    m = Model(name, "items", "route_" + name)
    ns = m.database + "." + m.collection
    primary, assign = owners.assignment(m.database, first)
    ranges = partitions.Intervals(primary)
    copies = {s: [] for s in SHARDS}
    starts = {s: Ref("beforeMove" + s, Kind.WALL_TIME) for s in SHARDS}
    m.steps.extend((assign, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
    m.issue({"insert": m.collection, "documents": [{"_id": k, "code": k * 10} for k in KEYS]})
    index = metadata_cluster.Index("candidate", "code")
    create = {"createIndexes": m.collection, "indexes": [index.specification()], "$db": m.database}
    m.steps.append(Step((*routing.WIRE, "orphan.candidate"), create, ok()))
    live = m.state.data
    require(len({octets(d) for d in live.values()}) == 1, "identical BSON widths")
    m.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    partitions.catalog(m, ranges, initial=True)

    def split_and_move(cut, destination, wait):
        donor = ranges.owner(cut)
        ranges.split(cut)
        m.steps.append(routing.admin("chunk.middle", {"split": ns, "middle": {"_id": cut}}, ok()))
        selector, accepted = ranges.move(destination, point=cut)
        require(accepted, "registered destination")
        cmd = {"moveChunk": ns, "to": destination, **selector}
        if wait:
            cmd["_waitForDelete"] = True
        else:
            copies[donor].extend(d.copy() for k, d in live.items() if ranges.index(k) == ranges.index(cut))
        m.steps.append(routing.admin("manual.move", cmd, ok()))
        partitions.catalog(m, ranges)
        entries = []
        for shard in SHARDS:
            query = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
            indexes = Bag([dedicated_auto.ready_index(i) for i in (metadata_indexes.PRIMARY, index)])
            args = ((*routing.WIRE, "orphan.candidate"), query, placement.cursor(indexes, ns))
            m.steps.append(owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True))
            owned = [d for k, d in live.items() if ranges.owner(k) == shard]
            require(owned and all(ranges.owner(d["_id"]) != shard for d in copies[shard]),
                    "owners and retained copies are disjoint on each shard")
            mean = stats.physical(m, shard, owned, copies[shard])
            entries.append(stats.counts(shard, owned, copies[shard], mean))
        query = {"aggregate": 1, "pipeline": [{"$shardedDataDistribution": {}}, {"$match": {"ns": ns}}],
                 "cursor": {}}
        expected = placement.cursor([Contains({"ns": ns, "shards": Bag(entries)})])
        m.steps.append(routing.admin("distribution.uniform", query, expected))
        m.steps.append(assess(ns, live, copies))
        # Every analysis is followed by the same routed five-row read.
        analysis_command.readback(m)
        read = m.steps[-1]
        m.steps[-1] = replace(read, rules=(*read.rules, "orphan.logical"))
        for shard in SHARDS:
            if copies[shard]:
                elapsed = WithinDelay(starts[shard], SECONDS * 1000)
                m.steps.append(direct(shard, {"hello": 1}, ok(localTime=elapsed)))

    # The first, blocking migration establishes a clean split before
    # either retention interval. Later migrations have distinct donors.
    split_and_move(0, other, True)
    for shard, reading in starts.items():
        key = dedicated_auto.DELAY
        m.steps.append(direct(shard, {"getParameter": 1, key: 1}, ok(**{key: Number(SECONDS, True)})))
        m.steps.append(direct(shard, {"hello": 1}, ok(localTime=Bind(reading.name, reading.kind))))
    split_and_move(-5, other, wait_left)
    split_and_move(5, first, wait_right)
    m.steps.append(owners.primary_row(m.database, first))
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [history(*args) for args in product(SHARDS, (False, True), (False, True))]
