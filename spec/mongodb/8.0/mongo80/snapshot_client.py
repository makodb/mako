"""libmongoc snapshot session, time getter and operation boundaries."""

from copy import deepcopy
from dataclasses import replace

from .histories import seed
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Ref, require


def read_concern(call, rc, rule):
    """Initial read commands carry the concern. Cursor continuations omit it."""
    events = []
    for item in call.expect.fields["events"]:
        old = item["command"]
        initial = not events
        require(item["name"] in ("find", "aggregate") if initial else item["name"] == "getMore",
                "initial read followed only by continuations")
        if initial and rc is not None:
            command = Contains({**old.fields, "readConcern": rc}, old.absent)
        else:
            command = Contains(old.fields, (*old.absent, "readConcern"))
        events.append({**item, "command": command})
    require(events, "read command required")
    expect = Contains({**call.expect.fields, "events": events}, call.expect.absent)
    return replace(call, rules=(*call.rules, rule), expect=expect)


class SnapshotClient(SessionClient):
    def __init__(self, name):
        super().__init__("snapshot_" + name)
        self.view = None
        self.time = None

    def begin(self):
        self.start(snapshot=True)
        self.method("session_get_snapshot_time", "client.snapshot_unset", success=False)
        empty = self.calls.pop()
        self.calls.append(replace(empty, expect=Contains(empty.expect.fields, ("error", "time"))))
        self.method("session_start_transaction", "client.snapshot_txn", success=False,
                    error=Contains({"invalidState": True, "message": Kind.NONEMPTY}))

    def read(self, operation):
        require(self.active is not None and operation in ("find", "aggregate"), "snapshot session read")
        first = self.view is None
        if first:
            self.view = deepcopy(self.data)
        current, self.data = self.data, self.view
        try:
            if operation == "find":
                self.find({}, sort={"_id": 1}, batchSize=2)
            else:
                self.aggregate([{"$sort": {"_id": 1}}], batchSize=2)
        finally:
            self.data = current
        rc = {"level": "snapshot"}
        if not first:
            rc["atClusterTime"] = self.time
        self.calls.append(read_concern(self.calls.pop(), rc, "client.snapshot_read"))
        self.time = Ref("pinned")
        self.method("session_get_snapshot_time", "client.snapshot_time",
                    time=Bind(self.time.name, Kind.LOGICAL_TIME) if first else self.time)

    def modify_outside(self):
        require(self.active is not None and self.view is not None, "snapshot first")
        session, self.active = self.active, None
        try:
            self.insert([{"_id": 6, "v": 60}])
            self.update({"_id": 2}, {"$inc": {"v": 7}})
            self.delete({"_id": 3})
        finally:
            self.active = session


def histories():
    for first, second in (("find", "aggregate"), ("aggregate", "find")):
        c = SnapshotClient(first)
        c.insert(seed(), many=True)
        c.begin()
        c.read(first)
        c.modify_outside()
        c.read(second)
        c.read(first)
        c.end()
        c.find({}, sort={"_id": 1})
        yield c.finish()

    c = SessionClient("snapshot_non_snapshot")
    c.start()
    c.method("session_get_snapshot_time", "client.snapshot_ordinary", success=False,
             error=Contains({"sessionFailure": True, "message": Kind.NONEMPTY}))
    c.end()
    yield c.finish()
