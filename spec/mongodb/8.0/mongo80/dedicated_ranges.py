"""Application chunks block a config-shard drain independently of its primary."""

from dataclasses import replace

from . import dedicated, owners, partitions, placement, replica, routing
from .model import Model
from .terms import Bind, Contains, History, IfPresent, Kind, Number, Ref, SameInteger, Step, ok, require


SUITE = "dedicated-ranges"
TOTAL = Ref("donorChunks", Kind.POSITIVE)


def start(db):
    return routing.admin("dedicated.sharded_start", {dedicated.COMMAND: 1},
                         ok(state="started", shard=routing.SHARD, dbsToMove=[db], collectionsToMove=IfPresent([])))


def pending(db):
    # The member can also own internal chunks. Capture the whole donor's
    # total with a predicate, independently of the user collection map.
    count = {"count": "chunks", "query": {"shard": routing.SHARD}, "$db": "config"}
    yield Step((*routing.WIRE, "dedicated.chunk_total"), count, ok(n=Bind(TOTAL.name, TOTAL.kind)))
    remaining = Contains({"chunks": SameInteger(TOTAL), "dbs": Number(1, True),
                          "collectionsToMove": Number(0, True), "jumboChunks": Number(0, True)})
    reply = ok(state="ongoing", remaining=remaining, dbsToMove=[db], collectionsToMove=IfPresent([]))
    yield routing.admin("dedicated.chunk_total", {dedicated.COMMAND: 1}, reply)


def violation(ns):
    step = Step((*routing.WIRE, "dedicated.violation", "placement.status"),
                {"balancerCollectionStatus": ns, "$db": "admin"},
                ok(balancerCompliant=False, firstComplianceViolation="draining", chunkSize=Number(128)))
    return placement.sized(step, "dedicated.range_size", 128)


def single(m):
    ns = m.database + "." + m.collection
    primary, choose = owners.assignment(m.database, routing.SHARD)
    ranges = partitions.Intervals(primary)
    m.steps.extend((choose, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
    m.issue({"insert": m.collection, "documents": [partitions.row(k) for k in (-7, 20, 0, 4)]})
    m.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    partitions.catalog(m, ranges, initial=True)
    return ranges


def program(split, *, restart=False):
    require(type(split) is type(restart) is bool, "one range drain path")
    name = "dedicated_ranges_" + ("shared" if split else "drop") + ("_restart" if restart else "")
    m = Model(name, "items", "route_" + name)
    db = m.database
    ranges = partitions.prepare(m, equality=True) if split else single(m)
    stopped = routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off"))
    m.steps.extend((stopped, start(db), dedicated.listing("draining")))
    if restart:
        m.steps.extend(replace(s, preserve=("partitionId",)) if s.reopen_before else s
                       for s in dedicated.restart("draining"))
    m.steps.extend((stopped, *pending(db), owners.primary_row(db, routing.SHARD)))
    partitions.catalog(m, ranges)
    partitions.resident(m, ranges)
    if split:
        # No interval may switch owners while the balancer is off.
        for key in (0, 20):
            partitions.issue(m, {"update": m.collection, "updates": [{"q": {"_id": key},
                              "u": {"$inc": {"rank": 1}}}]})
        partitions.reads(m)
        partitions.resident(m, ranges)
        partitions.catalog(m, ranges)
        m.steps.append(violation(db + "." + m.collection))
    else:
        m.steps.extend((
            Step((*routing.WIRE, "catalog.drop", "dedicated.range_drop"),
                 {"drop": m.collection, "$db": db}, ok()),
            routing.admin("dedicated.blocked", {dedicated.COMMAND: 1}, dedicated.ongoing(db)),
            owners.change(db, owners.SHARD), owners.primary_row(db, owners.SHARD),
            routing.admin("balance.toggle", {"balancerStart": 1}, ok()),
            dedicated.completion(), dedicated.listing("only"), dedicated.catalog(),
        ))
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return (program(False), program(True))


def recovery():
    return (program(False, restart=True), program(True, restart=True))
