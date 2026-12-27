"""Per-namespace usage on an isolated process with one scheduled writer."""

from .model import Model
from .terms import Bind, Contains, History, Kind, Metric, Ref, Step, ok, require

EVENTS = {"insert": ("insert", "writeLock"), "update": ("update", "writeLock"),
          "delete": ("remove", "writeLock"), "find": ("queries", "readLock"),
          "aggregate": ("commands", "readLock")}
FIELDS = ("total", "readLock", "writeLock", "queries", "getmore", "insert", "update", "remove", "commands")


class Usage:
    def __init__(self, name):
        self.name = "usage_" + name
        self.steps = []
        self.counters = {}
        self.unreported = {}
        self.collections = {c: Model(self.name, c, "usage_" + name) for c in ("active", "idle")}
        for c in self.collections:
            self.issue({"insert": c, "documents": [{"_id": 0}]})
            self.issue({"find": c, "filter": {"_id": 0}})
        self.observe()

    def issue(self, command):
        name = next(iter(command))
        require(name in EVENTS, "operation without usage classification")
        c = command[name]
        model = self.collections[c]
        model.issue(command)
        require(not model.state.live, "single batch operations")
        self.steps.append(model.steps.pop())
        for category in (*EVENTS[name], "total"):
            key = (c, category)
            self.unreported[key] = self.unreported.get(key, 0) + 1

    def metric(self, key, delta):
        prev = self.counters.get(key)
        stamp = "_".join(key) + str(len(self.steps))
        self.counters[key] = Ref(stamp)
        return Bind(stamp, Metric(prev, delta) if prev else Kind.NONNEGATIVE)

    def observe(self):
        totals = {}
        rules = ["wire.frame", "wire.body", "diagnostic.top"]
        if self.counters:
            rules.append("diagnostic.account")
        for c, model in self.collections.items():
            fields = {}
            for category in FIELDS:
                delta = self.unreported.get((c, category), 0)
                count = self.metric((c, category, "count"), delta)
                duration = self.metric((c, category, "time"), None if delta else 0)
                fields[category] = Contains({"count": count, "time": duration})
            totals[model.database + "." + c] = Contains(fields)
        self.unreported.clear()
        self.steps.append(Step(tuple(rules), {"top": 1, "$db": "admin"}, ok(totals=Contains(totals))))

    def finish(self):
        require(not self.unreported, "last observed counters must cover every operation")
        return History(self.name, tuple(self.steps))


def histories():
    m = Usage("crud")
    m.issue({"insert": "active", "documents": [{"_id": 1, "v": 3}]})
    m.observe()
    m.issue({"update": "active", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 1}}}]})
    m.issue({"find": "active", "filter": {"_id": 1}})
    m.observe()
    m.issue({"delete": "active", "deletes": [{"q": {"_id": 1}, "limit": 1}]})
    m.observe()
    m.issue({"find": "idle", "filter": {"_id": 0}})
    m.observe()
    yield m.finish()

    m = Usage("aggregate")
    m.issue({"aggregate": "active", "pipeline": [{"$match": {"_id": 0}}], "cursor": {}})
    m.observe()
    yield m.finish()
