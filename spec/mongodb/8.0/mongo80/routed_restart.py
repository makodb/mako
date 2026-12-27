"""Resume by namespace or by a pre-drop event through mongos."""

from dataclasses import replace

from . import owners, replica, routing
from .snapshot import majority
from .stream_restart import Restart
from .streams import WIRE
from .terms import Contains, Kind, Long, OneOf, Step, fail, ok, require

SUITE = "routed-stream-restart"
PREFIX = "stream_restart_routed_"


def without_agreement(expect):
    """Keep both cursor ID alternatives during static handle discovery."""
    cursor = expect.fields["cursor"]
    choice = cursor.fields["id"]
    if type(choice) is not OneOf:
        return expect
    static = replace(cursor, fields={**cursor.fields, "id": replace(choice, agreement=None)})
    return replace(expect, fields={**expect.fields, "cursor": static})


class Routed(Restart):
    def __init__(self, label, *, size, invalidate_only=False, simple=False):
        require(type(size) is int and size in (1, 2), "one full event batch or room for another event")
        label += "_batch" + str(size)
        super().__init__("routed_" + label, False, database="catalog_route_watch_" + label, seed=False)
        self.size = size
        self.invalidate_only = invalidate_only
        self.simple = simple

    def _watch(self, options):
        request = super()._watch(options)
        if self.simple:
            request["collation"] = {"locale": "simple"}
        if self.invalidate_only and not options:
            request["pipeline"].append({"$match": {"operationType": "invalidate"}})
        return request

    def open(self, **options):
        super().open(**options)
        step = self.model.steps[-1]
        rules = {"stream.watch": "rwatch.open"}
        if self.invalidate_only:
            # The release example deliberately starts a new, unfiltered pipeline.
            rules["stream.resume"] = "rwatch.unfiltered"
        self.model.steps[-1] = replace(step, rules=tuple(rules.get(k, k) for k in step.rules))
        if self.invalidate_only and not options:
            self.mark("rwatch.filter")

    def _finish_cursor(self, stale):
        # The published change-stream helper fills a batch of one and
        # checks exhaustion on the next getMore. With room in the batch
        # the original cursor may instead already be closed.
        event = self.model.steps[-1]
        handle = stale["getMore"]
        cursor = event.expect.fields["cursor"]
        require("stream.invalidate" in event.rules and handle == event.request["getMore"],
                "last event of this cursor")
        drained = ok(cursor=Contains({"id": Long(0), "ns": self.ns, "nextBatch": [],
                                      "postBatchResumeToken": Kind.TOKEN}))
        if self.size == 2:
            name = "routedClosure" + str(self.serial)
            handle = OneOf((handle, Long(0)), agreement=name)
            drained = OneOf((drained, fail(43)), agreement=name)
        cursor = replace(cursor, fields={**cursor.fields, "id": handle})
        expected = replace(event.expect, fields={**event.expect.fields, "cursor": cursor})
        self.model.steps[-1] = replace(event, rules=(*event.rules, "rwatch.last"),
                                       request={**event.request, "batchSize": self.size}, expect=expected)
        self.model.steps.append(Step((*WIRE, "rwatch.closed"), stale, drained))
        super()._finish_cursor(stale)


def missing(twice, size=1):
    """Open before creation. Distinguish a new drop from a repeated old one."""
    require(type(twice) is bool, "choose one or two invalidations")
    m = Routed("twice" if twice else "filtered", size=size, invalidate_only=not twice)
    m.model.steps.append(routing.enable(m.database, routing.SHARD))
    m.open()
    if twice:
        m.model.issue({"create": m.collection})
        m.remove("drop")
        first = m.terminal("drop")
        m.model.issue({"create": m.collection})
        m.remove("drop")
        m.open(startAfter=first)
        token = m.terminal("drop", replay=True)
    else:
        majority(m.model, {"insert": m.collection, "documents": [{"_id": 1}]})
        m.remove("drop")
        stale = m._request()
        token = m._notice("invalidate", "stream.invalidate")
        m.mark("rwatch.visible")
        m._finish_cursor(stale)
    m.open(startAfter=token)
    m.empty()
    m.write("insert", 2, {"generation": 3 if twice else 2})
    m.next()
    m.mark("stream.recreated")
    m.empty()
    m.close()
    return replace(m.finish(), profile=replica.ROUTER)


class Sharded(Routed):
    """The log outlives the dropped collection and its routing metadata."""

    def __init__(self, field, simple, size):
        require(field in ("_id", "side") and type(simple) is bool, "ranged index and collation")
        super().__init__(f"across_{field}_{int(simple)}", simple=simple, size=size)
        self.field = field
        self.delivered = {}
        _, assign = owners.assignment(self.database, routing.SHARD)
        self.model.steps.append(assign)
        self.model.steps.append(routing.admin("chunk.quiesce", {"balancerStop": 1}, ok()))
        self.model.issue({"create": self.collection})
        if field != "_id":
            self.model.issue({"createIndexes": self.collection, "indexes": [{"key": {field: 1}, "name": field + "_1"}]})
        self.model.steps.extend((
            routing.admin("rwatch.shard", {"shardCollection": self.ns, "key": {field: 1}}, ok()),
            routing.admin("chunk.middle", {"split": self.ns, "middle": {field: 10}}, ok()),
            routing.admin("target.split", {"moveChunk": self.ns, "to": owners.SHARD,
                                           "find": {field: 10}, "_waitForDelete": True}, ok())))
        majority(self.model, {"insert": self.collection, "documents": [{"_id": 1, "side": 0}, {"_id": 11, "side": 10}]})

    def insert(self, key):
        self.write("insert", key, {"side": key - 1})
        self.log[-1] = replace(self.log[-1], shard_key=(self.field,))

    def next(self):
        replay = self.index in self.tokens
        delivered = super().next()
        self.mark("rwatch.key")
        if replay:
            self.mark("rwatch.replay")
        return delivered

    def _notice(self, name, rule, **details):
        identity = self.delivered.get(name)
        token = super()._notice(name, rule, identity=identity, **details)
        if identity is None:
            self.delivered[name] = token, self.clock
        else:
            self.mark("rwatch.replay")
        return token


def across(field, simple, size=1):
    m = Sharded(field, simple, size)
    m.open()
    m.empty()
    m.insert(3)
    m.insert(13)
    first, _ = m.next()
    m.remove("drop")
    m.next()
    m.terminal("drop")
    m.open(resumeAfter=first)
    m.next()
    m.terminal("drop")
    return replace(m.finish(), profile=replica.SHARDS)


def paired():
    for field in "_id", "side":
        for simple in False, True:
            for size in 1, 2:
                yield across(field, simple, size)


def histories():
    for size in 1, 2:
        yield missing(False, size)
        yield missing(True, size)
    yield from paired()
