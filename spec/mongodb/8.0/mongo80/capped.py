"""Serial capped inserts, retention, resizing and copy operations."""

from copy import deepcopy
from dataclasses import replace

from .catalog import Catalog
from .histories import read_all
from .model import Model
from .query import simple
from .statistics import octets, sample
from .terms import Contains, Kind, Long, Number, SourceReview, Step, fail, ok, require

WIRE = ("wire.frame", "wire.body")
ROOM = 65536


class Collection:
    def __init__(self, name, collection="events"):
        self.m = Model("capped_" + name, collection, "catalog_capped_" + name)
        self.size = None
        self.maximum = None

    @property
    def name(self):
        return self.m.collection

    @property
    def data(self):
        return self.m.state.data

    def emit(self, request, expected, *rules):
        self.m.steps.append(Step((*WIRE, *rules), {**request, "$db": self.m.database}, expected))

    def create(self, size=ROOM, maximum=None):
        require(not self.m.state.catalog.exists, "fresh collection")
        body = {"create": self.name, "capped": True, "comment": {"purpose": "retention"}}
        if size is None:
            self.emit(body, fail(), "capped.required")
            return
        require(type(size) is int and size in (4096, ROOM), "aligned byte limit")
        body["size"] = size
        if maximum is not None:
            require(type(maximum) is int and maximum > 0, "positive document cap")
            body["max"] = maximum
        self.emit(body, ok(), "capped.create")
        self.m.state.catalog.exists = True
        self.size = size
        self.maximum = maximum

    def resize(self, *, size=None, maximum=None):
        require(self.size and (size is not None or maximum is not None), "existing capped collection")
        body = {"collMod": self.name}
        if size is not None:
            require(type(size) is int and size in (0, 4096, ROOM), "aligned size or zero challenge")
            body["cappedSize"] = size
        if maximum is not None:
            require(type(maximum) is int and maximum >= 0, "nonnegative document limit")
            body["cappedMax"] = maximum
        if size == 0:
            self.emit(body, fail(), "capped.invalid")
            return
        self.emit(body, ok(), "capped.resize")
        if size is not None:
            self.size = size
        if maximum is not None:
            self.maximum = maximum or None
        self.m.state.durable = False

    def insert(self, key, length=64):
        row = sample(key, length)
        require(key not in self.data and (self.size is None or length <= self.size),
                "fresh, individually storable record")
        self.m.issue({"insert": self.name, "documents": [row]})
        if self.size is not None:
            while ((self.maximum and len(self.data) > self.maximum)
                   or sum(octets(r) for r in self.data.values()) > self.size):
                del self.data[next(iter(self.data))]
            step = self.m.steps.pop()
            self.m.steps.append(replace(step, rules=(*step.rules, "capped.retain")))

    def stats(self):
        fields = {"ns": self.m.database + "." + self.name, "capped": self.size is not None,
                  "count": Number(len(self.data)), "size": Number(sum(map(octets, self.data.values())))}
        if self.size is not None:
            fields["maxSize"] = Number(self.size)
            if self.maximum is not None:
                fields["max"] = Number(self.maximum)
        self.emit({"collStats": self.name}, ok(**fields), "capped.stats", "stats.bson")

    def natural(self, direction=1):
        require(self.size and type(direction) is int and direction in (-1, 1), "serial natural read")
        rows = deepcopy(list(self.data.values())[::direction])
        require(len(rows) < 101, "single small batch")
        request = {"find": self.name, "hint": {"$natural": direction}}
        body = Contains({"id": Long(0), "ns": self.m.database + "." + self.name, "firstBatch": rows})
        self.emit(request, ok(cursor=body), "capped.natural", "cursor.reply", "cursor.end")

    def copy(self, destination=None):
        require(self.m.state.catalog.exists and self.size is None
                and sum(map(octets, self.data.values())) < ROOM, "small uncapped source")
        options = {"size": ROOM, "writeConcern": {"w": 1}, "comment": "migration"}
        if destination is None:
            self.emit({"convertToCapped": self.name, **options}, ok(), "capped.convert")
            self.m.state.catalog = Catalog(exists=True)
            self.m.state.durable = False
            self.size = ROOM
            return self
        request = {"cloneCollectionAsCapped": self.name, "toCollection": simple(destination), **options}
        if destination == self.name:
            self.emit(request, fail(), "capped.distinct")
            return None
        self.emit(request, ok(), "capped.clone")
        other = Collection("copy", destination)
        other.m.database = self.m.database
        other.m.steps = self.m.steps
        other.m.state.data = deepcopy(self.data)
        other.m.state.catalog.exists = True
        other.size = ROOM
        return other


def histories():
    c = Collection("count")
    c.create(None)
    c.m.issue({"listCollections": 1, "nameOnly": True, "filter": {"name": c.name}})
    c.create(maximum=3)
    for key in (31, 2, 17, 1, 78, 31):
        c.insert(key)
        c.natural()
    c.stats()
    c.natural(-1)
    c.m.issue({"listIndexes": c.name})
    c.resize(maximum=0)
    for key in (5, 8):
        c.insert(key)
    c.natural()
    yield c.m.finish()

    c = Collection("size")
    c.create(4096, 5)
    for key in (3, 1, 2):
        c.insert(key, 2304)
        c.stats()
        c.natural()
    yield c.m.finish()

    c = Collection("resize")
    c.create()
    for key in (3, 1, 2):
        c.insert(key, 2304)
    c.resize(size=0)
    c.stats()
    c.resize(size=4096)
    c.natural()
    c.insert(4, 2304)
    c.natural()
    c.stats()
    c.resize(size=ROOM, maximum=2)
    for key in (5, 6):
        c.insert(key, 2304)
    c.natural()
    c.stats()
    yield c.m.finish()

    c = Collection("copy")
    for key in (3, 1, 2):
        c.insert(key)
    c.m.issue({"createIndexes": c.name, "indexes": [{"name": "by_v", "key": {"v": 1}}]})
    c.copy(c.name)
    c.stats()
    other = c.copy("snapshot")
    c.insert(4)
    other.insert(5)
    for source in (c, other):
        source.stats()
        read_all(source.m)
    c.m.issue({"listIndexes": c.name})
    c.copy()
    c.stats()
    read_all(c.m)
    c.m.issue({"listIndexes": c.name})
    read_all(other.m)
    yield c.m.finish()

    c = Collection("scan")
    c.create()
    c.insert(7)
    c.stats()
    c.m.steps.append(Step((*WIRE, "settings.write"),
                          {"setParameter": 1, "notablescan": True, "$db": "admin"}, ok()))
    c.m.steps.append(Step((*WIRE, "settings.read"),
                          {"getParameter": 1, "notablescan": 1, "$db": "admin"}, ok(notablescan=True)))
    c.m.issue({"find": c.name})
    c.m.issue({"find": c.name, "filter": {"v": 70}})
    step = c.m.steps.pop()
    blocked = Contains({**fail(291).fields, "codeName": "NoQueryExecutionPlans"}, ("cursor",))
    c.m.steps.append(Step((*WIRE, "capped.scan"), step.request, blocked,
                          review=SourceReview("capped.exempt", step.expect)))
    c.emit({"find": c.name, "filter": {"v": 70}, "tailable": True},
           Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}, ("cursor",)),
           "capped.tail_scan")
    c.m.issue({"find": c.name, "filter": {"_id": 7}})
    c.m.steps.append(Step((*WIRE, "settings.write"),
                          {"setParameter": 1, "notablescan": False, "$db": "admin"}, ok(was=True)))
    c.m.steps.append(Step((*WIRE, "settings.read"),
                          {"getParameter": 1, "notablescan": 1, "$db": "admin"}, ok(notablescan=False)))
    c.m.issue({"find": c.name, "filter": {"v": 70}})
    yield c.m.finish()


def recovery():
    c = Collection("reopen")
    c.create(maximum=2)
    for key in (41, 5, 18):
        c.insert(key)
    c.m.issue({"fsync": 1, "lock": False})
    c.m.issue({"find": c.name, "sort": {"_id": 1}}, reopen_before=True)
    c.stats()
    c.natural()
    c.insert(3)
    c.natural()
    c.stats()
    return c.m.finish()
