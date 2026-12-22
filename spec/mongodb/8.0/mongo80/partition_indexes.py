"""Initial destination index builds during a small manual moveRange."""

from dataclasses import replace

from . import dedicated_auto, interval_moves, metadata_indexes, owners, partitions, placement, replica, routing
from .model import Model
from .terms import Bag, History, Step, ok, require


SUITE = "partition-indexes"
BUILD, READY, HINT = "manual.build", "manual.ready", "manual.hint"
EAST, LOCAL = owners.SHARD, routing.SHARD
RANK, EXPIRY = dedicated_auto.RANK, metadata_indexes.SHORT
CASES = {"whole": (0, 20), "interior": (1, 11), "empty": (5, 9),
         "lower": (1, None), "upper": (None, 11), "restart": (0, 10)}


def inspect(m, intervals, indexes, *, before=False):
    ns = m.database + "." + m.collection
    partitions.catalog(m, intervals)
    for shard in (LOCAL, EAST):
        if shard not in intervals.shards:
            continue
        identity = dedicated_auto.identity(m, shard)
        m.steps.append(replace(identity, rules=(*routing.WIRE, "partition.identity")))
        listing = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
        expected = Bag([dedicated_auto.ready_index(i) for i in (metadata_indexes.PRIMARY, *indexes)])
        args = ((*routing.WIRE, READY), listing, placement.cursor(expected, ns))
        m.steps.append(owners.DataStep(*args) if shard == EAST else Step(*args, on_member=True))
    if before:
        return
    # No immediate deletion guarantee on the donor. Check the exact physical
    # recipient and routed union, then membership through the rank index.
    interval_moves.observe(m, intervals)
    for hint in (RANK.name, RANK.specification()["key"]):
        request = {"find": m.collection, "filter": {"rank": {"$gte": 0}}, "hint": hint,
                   "sort": {"_id": 1}, "$db": m.database}
        rows = [row for key, row in sorted(m.state.data.items()) if intervals.owner(key) == EAST and row["rank"] >= 0]
        m.steps.append(owners.DataStep((*routing.WIRE, HINT), request, placement.cursor(rows, ns)))


def program(case):
    require(case in CASES, "registered first moveRange")
    name = "indexed_range_" + case
    m = Model(name, "items", "route_" + name)
    ns = m.database + "." + m.collection
    intervals = partitions.prepare(m, equality=True, distribute=False)
    indexes = (RANK,) if case in ("whole", "lower") else (RANK, EXPIRY)
    create = {"createIndexes": m.collection, "indexes": [i.specification() for i in indexes], "$db": m.database}
    m.steps.append(metadata_indexes.member(LOCAL, "seed", create, ok()))
    inspect(m, intervals, indexes, before=True)

    def move(low, high):
        interval_moves.selection(intervals, low, high)
        step = interval_moves.command(ns, low, high)
        m.steps.append(replace(step, rules=(*step.rules, BUILD)))
        inspect(m, intervals, indexes)

    move(*CASES[case])
    if case == "restart":
        move(10, 20)
        for step in owners.reopen():
            m.steps.append(replace(step, preserve=("partitionId",) if step.reopen_before else ()))
        inspect(m, intervals, indexes)
    require(intervals.owner(8) == EAST and 8 not in m.state.data, "fresh recipient insert")
    partitions.issue(m, {"insert": m.collection, "documents": [partitions.row(8)]})
    inspect(m, intervals, indexes)
    key = 8 if case == "empty" else 4
    require(intervals.owner(key) == EAST, "update a moved index key")
    update = {"q": {"_id": key}, "u": {"$set": {"rank": -1}}}
    partitions.issue(m, {"update": m.collection, "updates": [update]})
    inspect(m, intervals, indexes)
    return History(m.name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(key) for key in CASES if key != "restart"]


def recovery():
    return program("restart")
