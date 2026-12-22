"""Bounded schedules for the unified runner's two-client retry examples."""

from dataclasses import replace

from . import retry_writes as writes
from .client import Call, Client
from .terms import Contains, IfPresent, Kind, Labels, Number, TextIncludes, require


READ = "client.runner_read"
WRITE = "client.runner_batch"
DISABLED = "client.runner_single"
CONCERN = "client.runner_concern"
LABEL = "RetryableWriteError"
ISSUE = {"code": 91, "errmsg": "Replication is being shut down"}
READ_DB = "retryable-reads-tests"


def seed(size):
    return [{"_id": n, "x": n * 11} for n in range(1, size + 1)]


def insert(index):
    """A labeled command rejection, a disabled retry or two failed acknowledgments."""
    require(index in (3, 4, 5), "runner insert schedule")
    c = Client(f"published_retry_runner_{index}")
    c.insert(seed(2), many=True)
    enabled = index != 4
    if index == 3:
        c.insert(seed(4)[2:], many=True, ordered=True)
    else:
        c.insert([seed(3)[2]])
    call = c.calls[-1]
    original = call.expect.fields
    start, = original["events"]
    events = [writes.attempt(start, numbered=enabled)]
    if enabled:
        events.append(writes.attempt(start, True))
    receipts = []
    if index == 3:
        rule = WRITE
        actions = [{"error": {"ok": 0, "code": 189, "errmsg": "stepped down", "errorLabels": [LABEL]}}]
        ids = {str(i): doc["_id"] for i, doc in enumerate(call.request["documents"])}
        reply = Contains({**original["reply"].fields, "insertedIds": IfPresent(ids)})
        result = {"success": True, "reply": reply}
    elif index == 4:
        rule = DISABLED
        actions = ["close"]
        del c.data[call.request["document"]["_id"]]
        result = {"success": False, "error": Contains({"streamSocket": True, "message": Kind.NONEMPTY}),
                  "reply": Contains({"errorLabels": IfPresent(Labels((), (LABEL,)))})}
    else:
        rule = CONCERN
        actions = [{"append": {"writeConcernError": ISSUE, "errorLabels": [LABEL]}}] * 2
        receipts = [writes.receipt("insert", original["reply"])] * 2
        issue = Contains({"writeConcern": True, "code": ISSUE["code"], "message": TextIncludes((ISSUE["errmsg"],))})
        reply = Contains({"writeConcernErrors": [ISSUE], "errorLabels": Labels((LABEL,)), "insertedCount": 1})
        result = {"success": False, "error": issue, "reply": reply}
    rules = ("client.monitor", rule) + ((writes.ATTEMPT,) if enabled else ())
    outcome = Contains({**result, "events": events, "lostWriteReplies": receipts, "writeFaultsApplied": actions},
                       ("error",) if result["success"] else ())
    c.calls[-1] = replace(call, rules=rules, request={**call.request, "writeFaults": actions}, expect=outcome)
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica", retry_writes=enabled)


def read(index):
    require(index in range(5), "runner read schedule")
    c = Client(f"runner_retry_read_{index}")
    c.insert(seed(3), many=True)
    enabled = index != 2
    faults = [11600] if index == 0 else ["close"] * (2 if index == 3 else 1)
    if index == 0:
        c.aggregate([{"$match": {"_id": {"$gt": 1}}}, {"$sort": {"x": 1}}])
    elif index == 4:
        # The runner asserts successful exhaustion, without specifying the
        # contents of a deployment-wide list.
        req = {"api": "mongoc_client_find_databases_with_opts", "opts": {}, "collection": c.collection}
        start = {"name": "listDatabases", "database": "admin", "command": Contains({"listDatabases": 1})}
        c.calls.append(Call((), "listDatabases", req, Contains({"events": [start], "success": True}, ("error",))))
    elif index == 1:
        c.find({}, sort={"_id": 1}, limit=2)
    else:
        # Every allowed attempt is cut before dispatch. No result order
        # is observable and no server cursor is created.
        c.call("find_with_opts", {"filter": {}, "opts": {}}, (), [{"find": c.collection, "filter": {}}])
    call = c.calls[-1]
    start, = call.expect.fields["events"]
    if index == 1:
        shape = start["command"]
        limit = Number(call.request["opts"]["limit"], True)
        start = {**start, "command": Contains({**shape.fields, "limit": limit}, shape.absent)}
    events = [start] * (2 if enabled else 1)
    fields = call.expect.fields
    if len(faults) == len(events):
        fields = {"success": False, "rows": [], "error": Contains({"streamSocket": True, "message": Kind.NONEMPTY})}
    outcome = Contains({**fields, "events": events, "readFaultsApplied": faults},
                       ("error",) if fields["success"] else ())
    c.calls[-1] = replace(call, rules=("client.monitor", READ), expect=outcome,
                          request={**call.request, "readFaults": faults})
    return replace(c.finish(), profile="replica", retry_reads=enabled)
