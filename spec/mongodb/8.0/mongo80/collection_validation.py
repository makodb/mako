"""Validation failures from several ordinary commands in one collection bulk."""

from . import bulk_client, bulk_counts, collection_bulk as cb, descriptions, stable_client
from .client import Call, ClientHistory, event
from .terms import Bind, Contains, Kind, Long, Number, Ref, ok

PREFIX = "driver-cb_validation_"
CHECK = "client.collection_validation"
SETUP = "client.validator_string"


def error_pair(offset, local, key):
    """Bind message and opaque details before matching the C reply's translated index."""
    global_index = offset + local
    label = f"validation{global_index}"
    info = Contains({"failingDocumentId": key, "details": Contains({"operatorName": "$type"})})
    raw = {"index": local, "code": 121, "errmsg": Bind(label + "Message", Kind.NONEMPTY),
           "errInfo": Bind(label + "Info", info)}
    merged = {"index": global_index, "code": 121, "errmsg": Ref(label + "Message"),
              "errInfo": Ref(label + "Info")}
    return Contains(raw), Contains(merged)


def batch(ordered):
    b = cb.CollectionBulk("validation_ordered" if ordered else "validation_unordered", ordered=ordered)
    spec = {"create": b.collection, "validator": {"x": {"$type": "string"}}}
    b.calls.insert(0, bulk_counts.command(SETUP, "contract", spec, ok()))
    for k in (1, 2):
        b.append("insert", doc={"_id": k, "x": "start"})
    for k, value in ((1, "changed"), (2, 2), (1, 3)):
        b.append("update_one", {"_id": k}, {"$set": {"x": value}})
    for k, value in ((3, "last"), (4, 4)):
        b.append("insert", doc={"_id": k, "x": value})

    events, replies, failures = [], [], []

    def group(start, stop, n, invalid=()):
        kind = b.operations[start][0]
        ops = [op for _, op in b.operations[start:stop]]
        cmd = {kind: b.collection, cb.ARRAYS[kind]: ops, "ordered": ordered, "writeConcern": {"w": 1}}
        events.append(event(cmd, ("bypassDocumentValidation", "txnNumber")))
        response = ok(n=Number(n, True)).fields
        if kind == "update":
            response["nModified"] = Number(1, True)
        if invalid:
            response["writeErrors"] = []
            for local, key in invalid:
                raw, merged = error_pair(start, local, key)
                response["writeErrors"].append(raw)
                failures.append(merged)
        absent = ("writeConcernError",) if invalid else ("writeConcernError", "writeErrors")
        replies.append({"name": kind, "reply": Contains(response, absent)})

    group(0, 2, 2)
    group(2, 5, 1, [(1, 2)] if ordered else [(1, 2), (2, 1)])
    if not ordered:
        group(5, 7, 1, [(1, 4)])

    reply = {"nInserted": 2 if ordered else 3, "nMatched": 1, "nModified": 1, "nRemoved": 0,
             "nUpserted": 0, "writeErrors": failures}
    expected = Contains({"events": events, "serverReplies": replies, "server": Long(0), "code": 121,
                         "message": Kind.NONEMPTY, "reply": Contains(reply, ("writeConcernErrors", "upserted"))},
                        ("error",))
    request = {"api": cb.PREFIX + "execute", "observeServerReplies": True}
    rules = (CHECK, "client.collection_offsets", "client.collection_stop", "client.collection_groups", "client.monitor")
    b.calls.append(Call(rules, "insert", request, expected))
    b.record("get_server_id", "settings", value=descriptions.IDENTITY)
    b.record("destroy", "batch")
    data = {1: {"_id": 1, "x": "changed"}, 2: {"_id": 2, "x": "start"}}
    if not ordered:
        data[3] = {"_id": 3, "x": "last"}
    b.calls.extend(bulk_client.readback({"contract." + b.collection: data}))
    return ClientHistory("driver-" + b.name, tuple(b.calls))


def histories():
    yield from stable_client.ordinary([batch(True), batch(False)])
