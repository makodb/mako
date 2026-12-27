"""Watch changes across sharding and migrations of a live collection."""

from dataclasses import replace

from . import owners, partitions, replica, routed_txn, routing
from .model import Model
from .snapshot import majority
from .streams import Stream
from .terms import ok, require

SUITE = "stream-sharding"
PREFIX = "stream_shard_key_"


class Watch(Stream):
    def __init__(self, scope, label):
        require(scope in ("collection", "database"), "watch one collection or its database")
        name = "shard_key_" + label + "_" + scope
        super().__init__(name, database="catalog_route_watch_" + name, scope=scope, seed=False)
        _, select = owners.assignment(self.database, routing.SHARD)
        self.model.steps.extend((select, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
        self.sibling = Model(name + "_other", "neighbor", self.database)
        # Both namespaces use the same ordered command log but independent data.
        self.sibling.steps = self.model.steps
        for m, field in self.collections():
            m.issue({"create": m.collection})
            m.issue({"createIndexes": m.collection, "indexes": [{"key": {field: 1}, "name": field + "_1"}]})
        self.partitioned = self.moved = False
        self.regions = partitions.Intervals(routing.SHARD)

    def collections(self):
        return (self.model, "x"), (self.sibling, "y")

    def _watch(self, options):
        request = super()._watch(options)
        request["pipeline"].append({"$match": {"ns.coll": self.collection}})
        return request

    def mark(self, rule):
        step = self.model.steps[-1]
        self.model.steps[-1] = replace(step, rules=(*step.rules, rule))

    def open(self, **options):
        super().open(**options)
        step = self.model.steps[-1]
        rules = tuple(r for r in step.rules if r != "stream.watch")
        self.model.steps[-1] = replace(step, rules=(*rules, "shardwatch.filtered"))

    def shard(self):
        require(not self.partitioned and not self.moved, "initial ownership")
        for m, field in self.collections():
            require(bool(m.state.data), "populated collection")
            ns = self.database + "." + m.collection
            m.steps.extend((
                routing.admin("shardwatch.enable", {"shardCollection": ns, "key": {field: 1}}, ok()),
                routing.admin("shardwatch.divide", {"split": ns, "middle": {field: 10}}, ok())))
        self.regions.split(10)
        self.partitioned = True

    def move(self):
        require(self.partitioned and not self.moved, "split first")
        for m, field in self.collections():
            ns = self.database + "." + m.collection
            m.steps.append(routing.admin("shardwatch.move", {"moveChunk": ns, "to": owners.SHARD,
                                                           "find": {field: 10}, "_waitForDelete": True}, ok()))
        self.regions.move(owners.SHARD, point=10)
        self.moved = True

    def change(self, key, value):
        self.write("insert", key, {"x": value, "original": key})
        if self.partitioned:
            self.log[-1] = replace(self.log[-1], shard_key=("x",))
        # The same primary keys appear under a different partitioning key.
        majority(self.sibling, {"insert": self.sibling.collection, "documents": [{"_id": key, "y": value}]})

    def update(self, key):
        require(self.moved and key in self.model.state.data, "known row and shard key")
        self.write("update", key, {"$set": {"changed": key}})
        self.log[-1] = replace(self.log[-1], shard_key=("x",))

    def second(self, index):
        require(0 <= index < len(self.model.steps), "target the second router")
        # The caller selects the first step to send to the second listener.
        for i in range(index, len(self.model.steps)):
            step = self.model.steps[i]
            require(step.command in ("find", "aggregate", "getMore", "killCursors") and not step.on_member,
                    "router commands only")
            self.model.steps[i] = routed_txn.SecondRouter(**vars(step))

    def next(self):
        replay = self.index in self.tokens
        entry = self.log[self.index]
        result = super().next()
        self.mark("shardwatch.key" if entry.shard_key else "shardwatch.before")
        if replay:
            self.mark("shardwatch.replay")
        return result

    def finish(self):
        require(self.moved and self.handle is None, "finish both placements and close the watch")
        for m, field in self.collections():
            partitions.resident(m, self.regions, field=field)
        self.sibling.issue({"find": self.sibling.collection, "sort": {"_id": 1}})
        return replace(super().finish(), profile=replica.SHARDS)


def changed_key(scope, *, at_time=False):
    m = Watch(scope, "time" if at_time else "event")
    m.open()
    m.change(1, 3)
    token, stamp = m.next()
    m.shard()
    m.change(2, 6)
    m.next()
    m.move()
    m.change(3, 13)
    m.next()
    m.empty()
    m.close()
    if at_time:
        m.open(startAtOperationTime=stamp)
        m.next()
    else:
        m.open(resumeAfter=token)
    m.next()
    m.next()
    m.empty()
    m.close()
    return m.finish()


def updated_key(scope, *, at_time):
    m = Watch(scope, "update_time" if at_time else "update_event")
    m.change(1, 3)
    m.change(2, 13)
    m.shard()
    m.move()
    m.open()
    m.update(1)
    token, stamp = m.next()
    m.update(2)
    m.next()
    m.empty()
    m.close()
    m.change(3, 5)
    m.change(4, 10)
    if at_time:
        m.open(startAtOperationTime=stamp)
        m.next()
    else:
        m.open(resumeAfter=token)
    m.next()
    m.next()
    m.next()
    m.empty()
    m.close()
    return m.finish()


def second_router(prime):
    require(type(prime) is bool, "router metadata access")
    m = Watch("collection", "primed" if prime else "cold")
    m.open()
    m.change(1, 3)
    m.next()
    m.change(2, 13)
    m.next()
    if prime:
        # Establish routing before the split. Do not assume the contents
        # or freshness of the second process's cache afterwards.
        m.model.issue({"find": m.collection, "sort": {"_id": 1}})
        m.mark("shardwatch.prime")
        m.second(len(m.model.steps) - 1)
    m.shard()
    m.move()
    m.change(3, 4)
    m.next()
    m.change(4, 14)
    token, _ = m.next()
    m.change(5, 5)
    m.change(6, 10)
    m.close()
    switch = len(m.model.steps)
    m.open(resumeAfter=token)
    m.mark("shardwatch.switch")
    m.next()
    m.mark("shardwatch.suffix")
    m.next()
    m.mark("shardwatch.suffix")
    m.empty()
    m.close()
    m.second(switch)
    return replace(m.finish(), profile=replica.SHARD_ROUTERS)


def switches():
    for prime in False, True:
        yield second_router(prime)


def paired():
    for scope in "collection", "database":
        yield changed_key(scope)
        yield changed_key(scope, at_time=True)
        yield updated_key(scope, at_time=False)
        yield updated_key(scope, at_time=True)


def histories():
    yield from paired()
    yield from switches()
