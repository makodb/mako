"""One caller-owned write interrupted while another connection holds a backup lock."""

from dataclasses import replace

from .locks import Barrier, admin
from .terms import Bind, Contains, Kind, Long, Number, OneOf, Ref, Step, fail, ok


TOKEN = "backup_insert"
NS = "backup.reports"
TAG = "private-blocked-insert"


def snapshot(identity=None):
    query = {"ns": NS, "op": "insert", "command.comment": TAG}
    pipeline = [{"$currentOp": {"allUsers": True, "idleConnections": False}}, {"$match": query}]
    request = {"aggregate": 1, "pipeline": pipeline, "cursor": {}}
    rows = [] if identity is None else [Contains({
        "opid": identity, "ns": NS, "op": "insert", "active": True,
        "command": Contains({"insert": "reports", "comment": TAG})})]
    return admin("interrupt.confirm" if identity is None else "interrupt.active", request,
                 ok(cursor=Contains({"firstBatch": rows, "id": Long(0)})))


def interrupted():
    b = Barrier("interrupt")
    b.insert(1)
    b.acquire()
    query = {"currentOp": 1, "op": "insert", "ns": NS, "command.comment": TAG, "active": True}
    row = Contains({"opid": Bind(TOKEN, Kind.INTEGER), "op": "insert", "ns": NS, "active": True,
                    "command": Contains({"insert": "reports", "comment": TAG})})
    wait = admin("interrupt.observe", query, ok(fsyncLock=True, inprog=[row]))
    handle = Ref(TOKEN, Kind.INTEGER)
    cancel = admin("interrupt.cancel", {"killOp": 1, "op": handle, "comment": TAG}, ok(info=Kind.NONEMPTY))
    # Steps are ordered by completion. Dispatch the insert before the
    # first observation, then handle its reply after the cancellation.
    outside = Step(("wire.frame", "wire.body", "interrupt.scope"),
                   {"killOp": 1, "op": handle, "$db": "backup"}, fail())
    overlap = (replace(wait, pending=ok(fsyncLock=True, inprog=[])), outside, snapshot(handle), cancel)
    b.model.steps.extend(overlap)
    cmd = {"insert": "reports", "documents": [{"_id": 2}], "comment": TAG, "$db": "backup"}
    error = Contains({"index": Number(0, True), "code": Number(11601, True), "errmsg": Kind.NONEMPTY})
    failed = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [error]},
                      ("writeConcernError",))
    b.model.steps.append(Step(("wire.frame", "wire.body", "interrupt.write"), cmd,
                              OneOf((fail(11601), failed)), start_before=len(overlap)))
    b.model.steps.append(snapshot())
    b.release()
    b.read()
    b.insert(3)
    b.read()
    return b.finish()
