"""libmongoc clock advancement, causal defaults and concern composition."""

from dataclasses import replace

from . import bulk_client
from .causal import Clock, cluster
from .histories import seed
from .session_client import SessionClient
from .terms import Contains, TimeFloor, Timestamp, require


def inspect(client, operation, doc):
    client.method("session_get_operation_time", "client.operation_time", operationTime=operation)
    client.method("session_get_cluster_time", "client.cluster_time", cluster=doc)


def local():
    c = SessionClient("causal_local")
    c.start()
    op, doc = Timestamp(0), None
    inspect(c, op, doc)
    for sec, inc in [(1, 5), (1, 4), (1, 5), (1, 2**32 - 1), (2, 1), (1, 7)]:
        value = Timestamp(sec << 32 | inc)
        c.method("session_advance_operation_time", "client.advance_operation", {"time": value})
        if value.value > op.value:
            op = value
        inspect(c, op, doc)
        new = {"clusterTime": value}
        c.method("session_advance_cluster_time", "client.advance_cluster", {"cluster": new})
        if doc is None or value.value > doc["clusterTime"].value:
            doc = new
        inspect(c, op, doc)
    c.end()
    return c.finish()


class CausalClient(SessionClient):
    def __init__(self, mode, duplicate):
        super().__init__(f"causal_{mode}_{duplicate}")
        self.enabled = mode is not False
        self.clock = Clock()
        if duplicate:
            self.insert(seed(), many=True)
        self.start(**({} if mode is None else {"causalConsistency": mode}))
        inspect(self, Timestamp(0), None)

    def observe(self, level=None):
        require(self.active and level in (None, "majority"), "explicit causal operation")
        call = self.calls.pop()
        write = call.command in ("insert", "update", "delete", "bulkWrite")
        require(write or call.command in ("find", "aggregate"), "modeled causal operation")
        require(not (level and write), "write concern cannot set a read level")
        req = {**call.request, "observeTimes": True}
        if level:
            req["collectionReadConcern"] = level
        if write:
            req["opts"] = {**req.get("opts", {}), "writeConcern": {"w": "majority"}}
        expected = call.expect.fields
        events, replies = [], []
        previous = self.clock.cluster
        for item in expected["events"]:
            old = item["command"]
            fields, absent = dict(old.fields), list(old.absent)
            if write:
                fields["writeConcern"] = Contains({"w": "majority"})
            if previous:
                fields["$clusterTime"] = cluster(TimeFloor(previous))
            concern = self.clock.concern(level=level, enabled=self.enabled)
            if not events and concern:
                fields.update(concern)
            else:
                absent.append("readConcern")
            events.append({**item, "command": Contains(fields, tuple(absent))})
            replies.append(self.clock.observe())
        rules = [*call.rules, "client.clock_reply", "client.causal" if self.enabled else "client.noncausal"]
        expect = Contains({**expected, "events": events, "clocks": replies}, call.expect.absent)
        self.calls.append(replace(call, request=req, expect=expect, rules=tuple(rules)))
        inspect(self, self.clock.operation, cluster(self.clock.cluster))


def histories():
    yield local()
    yield bulk()
    for mode, duplicate in ((None, False), (True, True), (False, False)):
        c = CausalClient(mode, duplicate)
        if duplicate:
            c.insert([{"_id": 1, "v": 0}])
        else:
            c.insert(seed(), many=True)
        c.observe()
        c.find({}, sort={"_id": 1}, batchSize=2)
        c.observe("majority")
        c.update({"_id": 2}, {"$inc": {"v": 3}})
        c.observe()
        c.aggregate([{"$sort": {"_id": 1}}], batchSize=2)
        c.observe("majority")
        c.delete({"_id": 1})
        c.observe()
        c.find({}, sort={"_id": 1})
        c.observe()
        c.end()
        yield c.finish()


def bulk():
    c = CausalClient(True, False)
    c.find({}, sort={"_id": 1})
    c.observe("majority")
    a, b = c.collection, c.collection + "_other"
    call, state = bulk_client.execute({}, {"models": [
        {"insertOne": {"namespace": "contract." + a, "document": {"_id": 1, "v": 4}}},
        {"insertOne": {"namespace": "contract." + b, "document": {"_id": 1, "v": 5}}},
        {"updateOne": {"namespace": "contract." + b, "filter": {"_id": 1}, "update": {"$inc": {"v": 1}}}},
    ], "verboseResults": True})
    [event] = call.expect.fields["events"]
    cmd = Contains({**event["command"].fields, "lsid": {"id": c.active}}, ("txnNumber",))
    expect = Contains({**call.expect.fields, "events": [{**event, "command": cmd}]}, call.expect.absent)
    c.calls.append(replace(call, request={**call.request, "useSession": True},
                           expect=expect, rules=(*call.rules, "client.causal_bulk")))
    c.observe()
    for name in (a, b):
        c.collection, c.data = name, state["contract." + name]
        c.find({}, sort={"_id": 1})
        c.observe("majority")
    c.end()
    return c.finish()
