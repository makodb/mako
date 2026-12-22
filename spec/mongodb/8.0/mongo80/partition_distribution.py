"""Physical BSON distribution during and after a two-shard transfer."""

from . import dedicated_auto, dedicated_ranges, owners, partitions, placement, replica, routing
from .model import Model
from .statistics import octets
from .terms import Bag, Bind, Contains, History, Kind, Number, Ref, Step, WithinDelay, ok, require


SUITE = "partition-distribution"
LOCAL, EAST = routing.SHARD, owners.SHARD
TOTALS = "distribution.owners"
ORPHANS = "distribution.orphans"
CLOCK = "distribution.interval"


def counts(shard, owned, orphans):
    return Contains({"shardName": shard, "numOwnedDocuments": Number(len(owned), True),
                     "ownedSizeBytes": Number(sum(map(octets, owned)), True),
                     "numOrphanedDocs": Number(len(orphans), True),
                     "orphanedSizeBytes": Number(sum(map(octets, orphans)), True)})


def inspect(m, ranges, *, retained=(), equal_sizes=False, manual=False):
    require(set(ranges.shards) <= {LOCAL, EAST} and type(retained) is tuple, "one private pair")
    require(type(manual) is bool and (not manual or equal_sizes), "manual moves require fixed record sizes")
    require(not retained or manual or set(ranges.shards) == {EAST}, "only the last donor range may await cleanup")
    require(all(ranges.owner(d["_id"]) == EAST for d in retained) and
            len({d["_id"] for d in retained}) == len(retained), "retained documents belong to distinct moved rows")
    ns = m.database + "." + m.collection
    entries = []
    for shard in (LOCAL, EAST):
        owned = [d for k, d in m.state.data.items() if ranges.owner(k) == shard]
        orphans = retained if shard == LOCAL else ()
        if shard in ranges.shards or orphans:
            entries.append(counts(shard, owned, orphans))
    stages = [{"$shardedDataDistribution": {}}, {"$match": {"ns": ns}}]
    command = {"aggregate": 1, "pipeline": stages, "cursor": {}, "$db": "admin"}
    expected = placement.cursor([Contains({"ns": ns, "shards": Bag(entries)})])
    if equal_sizes:
        require(len({octets(d) for d in (*m.state.data.values(), *retained)}) == 1, "uniform BSON sizes")
    clauses = ("distribution.uniform" if equal_sizes else TOTALS,)
    if retained:
        clauses += ("manual.retained" if manual else ORPHANS,)
    m.steps.append(Step((*routing.WIRE, "stats.bson", *clauses), command, expected))


def equalize(m):
    """Give every record the same encoded width, including multibyte text."""
    for k in sorted(m.state.data):
        partitions.issue(m, {"update": m.collection, "updates": [{"q": {"_id": k},
                            "u": {"$set": {"label": "雪x"}}}]})
    require(len({octets(d) for d in m.state.data.values()}) == 1, "equal BSON record sizes")


def new_row(k, uniform):
    doc = partitions.row(k)
    return {**doc, "label": "雪z"} if uniform else doc


def program(layout, *, uniform=False):
    require(layout in ("shared", "sole"), "one stable placement after donor deletion")
    require(type(uniform) is bool, "fixed or variable record widths")
    name = "partition_distribution_" + layout + ("_fixed" if uniform else "")
    m = Model(name, "items", "route_" + name)
    if layout == "shared":
        ranges = partitions.prepare(m, equality=False)
    else:
        ranges = dedicated_ranges.single(m)
    if uniform:
        equalize(m)
    if layout == "sole":
        inspect(m, ranges)
        ranges.move(EAST, point=0)
        cmd = {"moveChunk": m.database + "." + m.collection, "find": {"_id": 0},
               "to": EAST, "_waitForDelete": True}
        m.steps.append(routing.admin("partition.expand", cmd, ok()))
        partitions.catalog(m, ranges)
    inspect(m, ranges)
    for k in (4, 20):
        label = "雪y" if uniform else "new label " + str(k) + " 雪"
        partitions.issue(m, {"update": m.collection, "updates": [{"q": {"_id": k},
                            "u": {"$set": {"label": label}}}]})
        inspect(m, ranges)
    for k in (-19, 7):
        partitions.issue(m, {"insert": m.collection, "documents": [new_row(k, uniform)]})
        inspect(m, ranges)
    partitions.issue(m, {"delete": m.collection, "deletes": [{"q": {"_id": 0}, "limit": 1}]})
    inspect(m, ranges)
    if layout == "sole":
        m.steps.extend((routing.admin("partition.sole", {"movePrimary": m.database, "to": EAST}, ok()),
                        owners.primary_row(m.database, EAST)))
        inspect(m, ranges)
    partitions.resident(m, ranges)
    return History(name, m.finish().steps, replica.SHARDS)


def waiting(*, uniform=False):
    require(type(uniform) is bool, "fixed or variable record widths")
    name = "partition_distribution_retained" + ("_fixed" if uniform else "")
    m = Model(name, "items", "route_" + name)
    ranges = dedicated_ranges.single(m)
    if uniform:
        equalize(m)
    retained = tuple(m.state.data.values())
    inspect(m, ranges)
    before = Bind("beforeDrain", Kind.WALL_TIME)
    after = WithinDelay(Ref(before.name, before.kind), 900_000)
    m.steps.extend((*dedicated_auto.parameter(900, change=False), dedicated_ranges.start(m.database),
                    routing.admin(CLOCK, {"hello": 1}, ok(localTime=before), member=True),
                    routing.admin("balance.toggle", {"balancerStart": 1}, ok()), dedicated_auto.moved()))
    ranges.move(EAST, point=0)
    inspect(m, ranges, retained=retained)
    # Only the recipient should gain the new row or change logical size.
    dedicated_auto.data(m, {"insert": m.collection, "documents": [new_row(11, uniform)]})
    inspect(m, ranges, retained=retained)
    m.steps.append(routing.admin(CLOCK, {"hello": 1}, ok(localTime=after), member=True))
    dedicated_auto.verify(m, ranges, False)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program("shared"), program("sole"), waiting(), program("shared", uniform=True),
            program("sole", uniform=True), waiting(uniform=True)]
