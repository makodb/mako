"""A single sharded user range evacuated by the balancer during conversion."""

from dataclasses import replace

from . import dedicated, dedicated_ranges, owners, partitions, placement, replica, routing
from .model import Model
from .terms import Contains, History, Kind, Ref, Step, ok, require


SUITE = "dedicated-auto"
WAIT = "dedicated.migrate"
UUID = Ref("partitionId", Kind.UUID)
DATA = "dedicated.migrated_data"


def identity(m, shard):
    require(shard in (owners.SHARD, routing.SHARD), "physical catalog member")
    query = {"listCollections": 1, "filter": {"name": m.collection}, "cursor": {}, "$db": m.database}
    row = Contains({"name": m.collection, "type": "collection", "info": Contains({"uuid": UUID})})
    args = ((*routing.WIRE, "dedicated.identity"), query, placement.cursor([row], m.database + ".$cmd.listCollections"))
    return owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True)


def moved():
    query = {"find": "chunks", "filter": {"uuid": UUID}, "projection": {"_id": 0, "shard": 1}, "$db": "config"}
    return Step((*routing.WIRE, WAIT), query, placement.cursor([{"shard": owners.SHARD}], "config.chunks"),
                pending=placement.cursor([{"shard": routing.SHARD}], "config.chunks"))


def data(m, request):
    m.issue(request)
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, DATA))


def verify(m, ranges):
    partitions.catalog(m, ranges)
    m.steps.append(identity(m, owners.SHARD))
    data(m, {"find": m.collection, "sort": {"_id": 1}})
    recipient = next(owners.resident(m, owners.SHARD))
    m.steps.append(replace(recipient, rules=(*routing.WIRE, DATA)))


def program(phase):
    require(phase in ("move", "restart", "complete"), "one evacuation schedule")
    name = "dedicated_auto_" + phase
    m = Model(name, "items", "route_" + name)
    db = m.database
    ranges = dedicated_ranges.single(m)
    m.steps.extend((identity(m, routing.SHARD), dedicated_ranges.start(db), dedicated.listing("draining"),
                    *dedicated_ranges.pending(db), routing.admin("balance.toggle", {"balancerStart": 1}, ok()),
                    moved()))
    ranges.move(owners.SHARD, point=0)
    verify(m, ranges)
    data(m, {"update": m.collection, "updates": [{"q": {"_id": 0}, "u": {"$inc": {"rank": 9}}}]})
    if phase == "restart":
        m.steps.extend(replace(s, preserve=(UUID.name,)) if s.reopen_before else s
                       for s in dedicated.restart("draining"))
    verify(m, ranges)
    m.steps.extend((owners.primary_row(db, routing.SHARD),
                    routing.admin("dedicated.migrated_primary", {"movePrimary": db, "to": owners.SHARD}, ok()),
                    owners.primary_row(db, owners.SHARD)))
    data(m, {"insert": m.collection, "documents": [partitions.row(11)]})
    verify(m, ranges)
    if phase == "complete":
        m.steps.extend((dedicated.completion(), dedicated.listing("only"), dedicated.catalog(),
                        owners.primary_row(db, owners.SHARD)))
        verify(m, ranges)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return (program("move"), program("complete"))


def recovery():
    return program("restart")
