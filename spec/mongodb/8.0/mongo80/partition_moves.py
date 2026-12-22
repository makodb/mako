"""Successive blocking chunk moves on an isolated two-shard cluster."""

from dataclasses import replace

from . import dedicated_auto, dedicated_ranges, metadata_indexes, owners, partitions, placement, replica, routing
from .model import Model
from .terms import Bag, History, Step, fail, ok, require


SUITE = "partition-moves"
RANK = dedicated_auto.RANK
LOCAL, EAST = routing.SHARD, owners.SHARD


def physical(m, shard, indexed):
    require(shard in (LOCAL, EAST) and type(indexed) is bool, "one owner and its ordinary catalog")
    step = dedicated_auto.identity(m, shard)
    yield replace(step, rules=(*routing.WIRE, "partition.identity"))
    indexes = [metadata_indexes.PRIMARY] + ([RANK] if indexed else [])
    rows = Bag([dedicated_auto.ready_index(i) for i in indexes])
    args = ((*routing.WIRE, "partition.ready"),
            {"listIndexes": m.collection, "cursor": {}, "$db": m.database},
            placement.cursor(rows, m.database + "." + m.collection))
    yield owners.DataStep(*args) if shard == EAST else Step(*args, on_member=True)


class Transfer:
    def __init__(self, choice, *, name=None, distribute=True):
        require(choice in ("whole", "left", "right", "repair", "restart"), "one blocking transfer sequence")
        name = name or "partition_moves_" + choice
        self.m = Model(name, "items", "route_" + name)
        self.ns = self.m.database + "." + self.m.collection
        self.indexed = set()
        self.map = (dedicated_ranges.single(self.m) if choice == "whole"
                    else partitions.prepare(self.m, equality=True, distribute=distribute))

    def inspect(self):
        m = self.m
        partitions.catalog(m, self.map)
        for shard in (LOCAL, EAST):
            if shard in self.map.shards:
                m.steps.extend(physical(m, shard, shard in self.indexed))
        partitions.resident(m, self.map)
        partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)

    def add_index(self, owner):
        require(owner in self.map.shards and owner not in self.indexed, "one new owner-local rank index")
        m = self.m
        request = {"createIndexes": m.collection, "indexes": [RANK.specification()], "$db": m.database}
        m.steps.append(metadata_indexes.member(owner, "seed", request, ok()))
        self.indexed.add(owner)
        m.steps.extend(physical(m, owner, True))

    def move(self, point):
        require(self.map.owner(point) == LOCAL, "only a donor chunk can be moved")
        missing = LOCAL in self.indexed and EAST not in self.indexed
        require(not missing or EAST in self.map.shards, "pre-existing recipient with stored data")
        request = {"moveChunk": self.ns, "find": {"_id": point}, "to": EAST, "_waitForDelete": True}
        if missing:
            step = routing.admin("partition.missing_index", request, fail())
        else:
            self.map.move(EAST, point=point)
            step = routing.admin("partition.expand", request, ok())
        self.m.steps.append(step)
        self.inspect()

    def reopen(self):
        for step in owners.reopen():
            rules = tuple(k for k in step.rules if k != "owners.restart")
            self.m.steps.append(replace(step, rules=(*rules, "partition.reopen"),
                                        preserve=("partitionId",) if step.reopen_before else ()))
        self.inspect()

    def finish(self):
        require(set(self.map.shards) == {EAST}, "one recipient owns all chunks")
        m = self.m
        m.steps.append(owners.primary_row(m.database, LOCAL))
        partitions.issue(m, {"update": m.collection, "updates": [{"q": {"_id": 0}, "u": {"$inc": {"rank": 9}}}]})
        self.inspect()
        m.steps.extend((routing.admin("partition.sole", {"movePrimary": m.database, "to": EAST}, ok()),
                        owners.primary_row(m.database, EAST)))
        partitions.issue(m, {"insert": m.collection, "documents": [partitions.row(27)]})
        self.inspect()
        return History(m.name, m.finish().steps, replica.SHARDS)


def program(choice):
    t = Transfer(choice)
    t.inspect()
    if choice == "whole":
        t.move(0)
        return t.finish()
    first, last = (-7, 20) if choice == "left" else (20, -7)
    if choice != "left":
        t.add_index(LOCAL)
        if choice == "repair":
            t.move(first)
        t.add_index(EAST)
    t.move(first)
    if choice == "restart":
        t.reopen()
    t.move(last)
    return t.finish()


def histories():
    return [program(p) for p in ("whole", "left", "right", "repair")]


def recovery():
    return program("restart")
