"""A populated ranged collection, split at two points on a two-shard router."""

from dataclasses import replace

from . import owners, placement, replica, routing
from .client import simple_commands
from .model import Model
from .terms import Bind, History, Kind, Ref, Step, fail, ok, require


class Intervals:
    """An endpoint belongs to the interval on its right."""

    def __init__(self, primary):
        require(primary in (routing.SHARD, owners.SHARD), "known primary")
        self.cuts = []
        self.shards = [primary]

    def index(self, key):
        require(type(key) is int, "integer shard key")
        return sum(cut <= key for cut in self.cuts)

    def split(self, cut):
        require(type(cut) is int and cut not in self.cuts, "new finite integer cut")
        i = self.index(cut)
        self.cuts.insert(i, cut)
        self.shards.insert(i + 1, self.shards[i])

    def owner(self, key):
        return self.shards[self.index(key)]

    def move(self, to, *, point=None, bounds=None):
        require((point is None) != (bounds is None), "exactly one selector")
        if bounds is not None:
            require(type(bounds) is tuple and len(bounds) == 2 and all(type(k) is int for k in bounds),
                    "two finite bounds")
            i = self.index(bounds[0])
            require(0 < i < len(self.cuts) and tuple(self.cuts[i-1:i+1]) == bounds, "one existing interval")
            selector = {"bounds": [{"_id": k} for k in bounds]}
        else:
            i = self.index(point)
            selector = {"find": {"_id": point}}
        accepted = to in (owners.SHARD, routing.SHARD)
        if accepted:
            require(self.shards[i] != to, "new owner")
            self.shards[i] = to
        return selector, accepted


def read_config(m, collection, criteria, fields, batch, **extra):
    request = {"find": collection, "filter": criteria, "projection": {"_id": 0, **fields},
               **extra, "$db": "config"}
    m.steps.append(Step((*routing.WIRE, "partition.map"), request, placement.cursor(batch, "config." + collection)))


def catalog(m, intervals, *, initial=False, identity="partitionId"):
    uuid = Ref(identity, Kind.UUID)
    read_config(m, "collections", {"_id": m.database + "." + m.collection}, {"uuid": 1},
                [{"uuid": Bind(uuid.name, uuid.kind) if initial else uuid}])
    read_config(m, "chunks", {"uuid": uuid}, {"shard": 1},
                [{"shard": s} for s in intervals.shards], sort={"min._id": 1})
    for i, (lo, hi) in enumerate(zip(intervals.cuts, intervals.cuts[1:]), 1):
        read_config(m, "chunks", {"uuid": uuid, "min._id": lo}, {"min": 1, "max": 1, "shard": 1},
                    [{"min": {"_id": lo}, "max": {"_id": hi}, "shard": intervals.shards[i]}])


def resident(m, intervals, *, field=None):
    for shard in (routing.SHARD, owners.SHARD):
        docs = [d for key, d in sorted(m.state.data.items())
                if intervals.owner(key if field is None else d[field]) == shard]
        request = {"find": m.collection, "sort": {"_id": 1}, "$db": m.database}
        args = ((*routing.WIRE, "partition.resident"), request,
                placement.cursor(docs, m.database + "." + m.collection))
        m.steps.append(owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True))


def issue(m, request, *, merge=False):
    handle = m.issue(request)
    step = m.steps[-1]
    rule = "partition.merge" if merge else "partition.target"
    m.steps[-1] = replace(step, rules=(*step.rules, rule))
    return handle


def reads(m):
    for value in (-1, 0, 19, 20):
        issue(m, {"find": m.collection, "filter": {"_id": value}})
    issue(m, {"find": m.collection, "filter": {"_id": {"$gte": -1, "$lte": 20}},
              "sort": {"_id": -1}}, merge=True)
    issue(m, {"find": m.collection, "sort": {"rank": -1, "_id": 1}, "projection": {"rank": 1},
              "skip": 2, "limit": 6}, merge=True)
    handle = issue(m, {"find": m.collection, "sort": {"_id": 1}, "batchSize": 4}, merge=True)
    while handle is not None:
        handle = issue(m, {"getMore": handle, "collection": m.collection, "batchSize": 4}, merge=True)


def row(key):
    return {"_id": key, "rank": (3 * key) % 7, "label": "item" + str(key)}


def prepare(m, *, equality, upper=20, distribute=True):
    require(type(distribute) is bool, "initial placement mode")
    db, coll = m.database, m.collection
    ns = db + "." + coll
    primary, choose = owners.assignment(db, routing.SHARD)
    intervals = Intervals(primary)
    m.steps.extend((choose, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
    m.issue({"insert": coll, "documents": [row(k) for k in (20, 0, 11, -7, 10, 1, 4, 19, 35, -1, 21)]})
    m.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    catalog(m, intervals, initial=True)
    for cut in (upper, 0):
        intervals.split(cut)
        m.steps.append(routing.admin("chunk.middle", {"split": ns, "middle": {"_id": cut}}, ok()))
    if not distribute:
        catalog(m, intervals)
        resident(m, intervals)
        return intervals
    for to in ("unregistered", owners.SHARD):
        selector, accepted = intervals.move(to, **({"point": 0} if equality else {"bounds": (0, upper)}))
        request = {"moveChunk": ns, "to": to, **selector, "_waitForDelete": True}
        rule = "partition.move" if accepted else "migration.target"
        m.steps.append(routing.admin(rule, request, ok() if accepted else fail()))
        catalog(m, intervals)
        resident(m, intervals)
    m.steps.append(owners.primary_row(db, primary))
    return intervals


def movement(*, equality):
    name = "partition_equality" if equality else "partition_bounds"
    m = Model(name, "items", "route_" + name)
    intervals = prepare(m, equality=equality)
    reads(m)
    for key in (18, 24):
        issue(m, {"insert": m.collection, "documents": [row(key)]})
        issue(m, {"insert": m.collection, "documents": [row(key)]})
    for key in (0, 20):
        issue(m, {"update": m.collection, "updates": [{"q": {"_id": key}, "u": {"$inc": {"rank": 10}}}]})
    for key in (4, 35):
        issue(m, {"delete": m.collection, "deletes": [{"q": {"_id": key}, "limit": 1}]})
    reads(m)
    resident(m, intervals)
    catalog(m, intervals)
    return History(m.name, m.finish().steps, replica.SHARDS)


def histories():
    return (movement(equality=True), movement(equality=False))


def client_ranges(upper=20):
    ranges = Intervals(routing.SHARD)
    ranges.split(upper)
    ranges.split(0)
    selector, accepted = ranges.move(owners.SHARD, bounds=(0, upper))
    require(accepted, "the middle interval moves to the second owner")
    return ranges, selector


def client_setup(c, db, upper=20):
    ns = db + "." + c.collection
    _, select = owners.assignment(db, routing.SHARD)
    calls = list(simple_commands("select", "client.owners_assign", [select]).steps)
    c.insert([row(k) for k in (-1, 0, 1, upper)], many=True)
    calls.extend(owners.in_database(c.calls, db))
    c.calls.clear()
    _, selector = client_ranges(upper)
    commands = [{"balancerStop": 1}, {"shardCollection": ns, "key": {"_id": 1}},
                {"split": ns, "middle": {"_id": upper}}, {"split": ns, "middle": {"_id": 0}},
                {"moveChunk": ns, **selector, "to": owners.SHARD, "_waitForDelete": True}]
    setup = [routing.admin("client.partition", cmd, ok()) for cmd in commands]
    calls.extend(simple_commands("split", "client.partition", setup).steps)
    return calls
