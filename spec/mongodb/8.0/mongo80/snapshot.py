"""Single-member snapshot reads with intervening majority writes."""

from copy import deepcopy
from dataclasses import replace

from .histories import seed
from .sessions import Sessions
from .terms import Bind, Contains, IfPresent, Kind, Ref, Step, fail, require


def majority(model, request):
    """Acknowledge the operation before using its effect as a read precondition."""
    require(next(iter(request)) in ("insert", "update", "delete", "findAndModify") and "writeConcern" not in request,
            "explicit majority write")
    model.issue(request)
    step = model.steps.pop()
    body = {**step.request, "writeConcern": {"w": "majority"}}
    model.steps.append(replace(step, request=body, rules=(*step.rules, "replica.majority")))


def timestamped(expect, command, stamp):
    fields = dict(expect.fields)
    if command == "distinct":
        fields["atClusterTime"] = stamp
    else:
        old = fields["cursor"]
        fields["cursor"] = Contains({**old.fields, "atClusterTime": stamp}, old.absent)
    return Contains(fields, expect.absent)


class Snapshots(Sessions):
    """Only times issued by an earlier read of this history can be selected."""

    def __init__(self, name):
        super().__init__("snapshot_" + name)
        self.views = {}

    def read(self, command, session, at=None):
        require(command in ("find", "aggregate", "distinct"), "snapshot read command")
        require(session in self.active, "active snapshot reader")
        require(at is None or at in self.views, "unknown snapshot time")
        current = self.model.state
        rows = current.data if at is None else self.views[at]
        require(not current.live and 0 < len(rows) < 101, "one nonempty snapshot batch")
        request = {
            "find": {"find": self.collection, "sort": {"_id": 1}},
            "aggregate": {"aggregate": self.collection, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}},
            "distinct": {"distinct": self.collection, "key": "v"},
        }[command]
        self.model.state = replace(current, data=deepcopy(rows))
        try:
            require(self.issue(request, session) is None, "single batch snapshot")
            step = self.model.steps.pop()
        finally:
            self.model.state = current

        rc = {"level": "snapshot"}
        if at is None:
            at = Ref("snapshot" + str(len(self.views)))
            self.views[at] = deepcopy(rows)
            stamp = Bind(at.name, Kind.LOGICAL_TIME)
            rule = "snapshot.select"
        else:
            rc["atClusterTime"] = at
            stamp = IfPresent(at)
            rule = "snapshot.at"
        expect = timestamped(step.expect, command, stamp)
        self.model.steps.append(replace(step, request={**step.request, "readConcern": rc},
                                        expect=expect, rules=(*step.rules, rule)))
        return at

    def invalid(self, at):
        require(at in self.views, "known snapshot for conflicting options")
        for cmd, rule in (
            ({"count": self.collection, "query": {"group": 1},
              "readConcern": {"level": "snapshot"}}, "snapshot.unsupported"),
            ({"find": self.collection,
              "readConcern": {"level": "snapshot", "atClusterTime": at, "afterClusterTime": at}},
             "snapshot.conflict"),
        ):
            body = {**cmd, "$db": self.model.database}
            self.model.steps.append(Step(("wire.frame", "wire.body", rule), body, fail(72)))


def histories():
    for first in ("find", "aggregate", "distinct"):
        m = Snapshots(first)
        c = m.collection
        a, b = m.start(), m.start()
        majority(m.model, {"insert": c, "documents": seed()})
        original = m.read(first, a)
        majority(m.model, {"insert": c, "documents": [{"_id": 6, "v": 60}]})
        after_insert = m.read("find", b)
        majority(m.model, {"update": c, "updates": [{"q": {"_id": 2}, "u": {"$inc": {"v": 7}}}]})
        majority(m.model, {"delete": c, "deletes": [{"q": {"_id": 3}, "limit": 1}]})
        m.read("find", a, original)
        m.read("aggregate", b, original)
        m.read("distinct", a, original)
        m.read("find", a, after_insert)
        m.read("distinct", b, after_insert)
        m.read("aggregate", b)
        if first == "find":
            m.invalid(original)
        m.issue({"find": c, "sort": {"_id": 1}})
        m.manage("endSessions", a, b)
        yield m.finish()
