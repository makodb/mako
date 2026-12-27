"""Statement-level receipts on mixed and repartitioned retryable batches."""

from dataclasses import replace

from . import bulk, replica
from .child_sessions import COLL, SID, end, local, start
from .routing import admin
from .terms import Bind, Contains, History, IfPresent, Kind, Long, Number, Ref, ok, require

SUITE = "retry-receipts"
ELECTION = Ref("election", Kind.OBJECT_ID)
TERM = Ref("currentTerm", Kind.POSITIVE_INT64)
SESSION = {"lsid": {"id": SID}, "txnNumber": Long(5)}
ROWS = [{"_id": n, "x": 0} for n in (1, 2)]
WRITES = ("insert", "update", "delete", "bulkWrite")
SPLIT = ((1, 2), (1,), (2,))
MIX = ((1,), (1, 2))


def begin(route):
    yield start()
    if not route:
        yield admin("receipt.primary", {"replSetGetStatus": 1}, ok(term=Bind(TERM.name, TERM.kind)))
        yield admin("receipt.primary", {"hello": 1},
                    ok(isWritablePrimary=True, electionId=Bind(ELECTION.name, ELECTION.kind)))


def inspect(db, docs):
    result = Contains({"ns": db + "." + COLL, "firstBatch": docs, "id": Long(0)})
    return local(db, "find.read", {"find": COLL, "sort": {"_id": 1}}, ok(cursor=result))


def metadata(expect, route):
    if route:
        return replace(expect, absent=(*expect.absent, "opTime", "electionId"))
    op_time = Contains({"ts": Kind.LOGICAL_TIME, "t": TERM})
    return replace(expect, fields={**expect.fields, "electionId": ELECTION, "opTime": op_time})


def receipt(expect, retried, *, single=False, bulk_write=False):
    key, other = ("retriedStmtId", "retriedStmtIds") if single else ("retriedStmtIds", "retriedStmtId")
    require(not single or len(retried) <= 1, "one findAndModify statement")
    require(not single or not bulk_write, "unique statement receipt format")
    # The bulk reply IDL declares an optional vector of previously executed
    # IDs. Only the ordinary CRUD fixtures assert omission for a new batch.
    if bulk_write and not retried:
        return replace(expect, fields={**expect.fields, key: IfPresent([])}, absent=(*expect.absent, other))
    if not retried:
        return replace(expect, absent=(*expect.absent, key, other))
    return replace(expect, fields={**expect.fields, key: retried[0] if single else retried},
                   absent=(*expect.absent, other))


def operations(db, command, ids):
    require(command in WRITES, "retryable write")
    documents = [ROWS[i - 1] for i in ids]
    if command == "bulkWrite":
        ops = [{"insert": 0, "document": doc} for doc in documents]
        body = {"bulkWrite": 1, "ops": ops, "nsInfo": [{"ns": db + "." + COLL}]}
        # Retry responses describe the original statement outcomes, indexed
        # relative to this request even when the statement moved in the batch.
        _, counts, items = bulk.transition({0: {}}, 1, ops, True, set())
        cursor = Contains({"ns": "admin.$cmd.bulkWrite", "id": Long(0), "firstBatch": items})
        return "admin", body, ok(**{k: Number(v, True) for k, v in counts.items()}, cursor=cursor)
    body = {command: COLL}
    if command == "insert":
        body.update(documents=documents)
    if command == "update":
        body.update(updates=[{"q": {"_id": i}, "u": {"$inc": {"x": 1}}} for i in ids])
    if command == "delete":
        body.update(deletes=[{"q": {"_id": i}, "limit": 1} for i in ids])
    return db, body, ok(n=len(ids), **({"nModified": len(ids)} if command == "update" else {}))


def batch(command, route, mixed, *, base=False):
    path = "router" if route else "primary"
    mode = "mix" if mixed else "split"
    db = "receipt_" + command.lower() + "_" + path + "_" + mode + ("_base" if base else "")
    steps = list(begin(route))
    if command in ("update", "delete"):
        steps.append(local(db, "insert.batch", {"insert": COLL, "documents": ROWS}, ok(n=2)))
    seen = set()
    for index, ids in enumerate(MIX if mixed else SPLIT):
        target, body, result = operations(db, command, ids)
        if base and index == 0:
            body.update(stmtId=ids[0])
        else:
            body.update(stmtIds=list(ids))
        prior = [i for i in ids if i in seen]
        result = receipt(metadata(result, route), prior, bulk_write=command == "bulkWrite")
        step = local(target, "receipt.mixed" if mixed else "receipt.split", {**body, **SESSION}, result)
        steps.append(replace(step, rules=(*step.rules, "receipt.router" if route else "receipt.primary")))
        seen.update(ids)
    data = [{**r, "x": int(command == "update")} for r in ROWS] if command != "delete" else []
    return History(db, (*steps, inspect(db, data), end()), replica.ROUTER if route else "replica")


def modify(route):
    db = "receipt_modify_" + ("router" if route else "primary")
    cmd = {"findAndModify": COLL, "query": ROWS[0], "update": {"$inc": {"x": 1}},
           "upsert": True, "stmtId": 1, **SESSION}
    expected = ok(value=None, lastErrorObject=Contains({"n": 1, "upserted": 1, "updatedExisting": False}))
    steps = [*begin(route)]
    for prior in ([], [1]):
        steps.append(local(db, "receipt.single", cmd, receipt(expected, prior, single=True)))
    return History(db, (*steps, inspect(db, [{"_id": 1, "x": 1}]), end()), replica.ROUTER if route else "replica")


def unsatisfiable():
    db = "receipt_unsatisfiable"
    target, body, result = operations(db, "bulkWrite", (1, 2))
    concern = {"w": 2, "wtimeout": 1000}
    info = Contains({"w": Number(2, True), "wtimeout": Number(1000, True), "provenance": "clientSupplied"})
    err = Contains({"code": 100, "codeName": "UnsatisfiableWriteConcern",
                    "errmsg": Kind.NONEMPTY, "errInfo": Contains({"writeConcern": info})})
    response = receipt(Contains({**result.fields, "writeConcernError": err}, ("writeErrors",)),
                       [], bulk_write=True)
    step = local(target, "receipt.concern", {**body, "writeConcern": concern}, response)
    return History(db, (step, inspect(db, ROWS)), "replica")


def histories():
    for route in False, True:
        for command in WRITES:
            yield batch(command, route, False)
            yield batch(command, route, False, base=True)
            yield batch(command, route, True)
        yield modify(route)
    yield unsatisfiable()
