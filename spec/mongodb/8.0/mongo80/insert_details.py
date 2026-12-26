"""CRUD prose 1 and 2. Preserve complete error information across the C API."""

from . import bulk_counts, collection_validation, server_faults, stable_client
from .client import Call, Client, event
from .terms import Bind, Contains, Kind, Number, Ref, TextIncludes, ok, same_pattern

SUITE = "crud/prose/insert"
WRITE = "client.validation_info"
SETUP = collection_validation.SETUP
CONCERN = "client.fault_insert_info"
WC = {"code": 100, "codeName": "UnsatisfiableWriteConcern", "errmsg": "Not enough data-bearing nodes",
      "errInfo": {"writeConcern": {"w": 2, "wtimeout": 0, "provenance": "clientSupplied"}}}


def insert(c, doc, *, concern):
    request = {"api": "mongoc_collection_insert_one", "collection": c.collection,
               "document": doc, "observeServerReplies": True}
    sent = event({"insert": c.collection, "documents": [doc]})
    if concern:
        response = Contains({**ok(n=Number(1, True)).fields, "writeConcernError": Contains(WC)}, ("writeErrors",))
        error = Contains({"code": WC["code"], "message": TextIncludes((WC["errmsg"],)), "writeConcern": True})
        out = Contains({"insertedCount": 1, "insertedId": doc["_id"],
                        "writeConcernErrors": [Contains(WC)]}, ("writeErrors",))
    else:
        info = Contains({"failingDocumentId": doc["_id"], "details": Contains({"operatorName": "$type"})})
        fields = {"index": 0, "code": 121, "errmsg": Kind.NONEMPTY}
        issue = Contains({**fields, "errInfo": Bind("validationInfo", info)})
        response = Contains({**ok(n=Number(0, True)).fields, "writeErrors": [issue]}, ("writeConcernError",))
        error = Contains({"domain": "server", "code": 121, "message": Kind.NONEMPTY, "writeConcern": False})
        item = Contains({**fields, "errInfo": Ref("validationInfo")})
        out = Contains({"insertedCount": 0, "writeErrors": [item]}, ("insertedId", "writeConcernErrors"))
    expected = Contains({"events": [sent], "serverReplies": [{"name": "insert", "reply": response}],
                         "success": False, "error": error, "reply": out})
    c.calls.append(Call((CONCERN if concern else WRITE, "client.monitor"), "insert", request, expected))


def validation():
    c = Client("insert_validation_info")
    spec = {"create": c.collection, "validator": {"x": {"$type": "string"}}}
    c.calls.append(bulk_counts.command(SETUP, "contract", spec, ok()))
    insert(c, {"_id": 7, "x": 1}, concern=False)
    c.find({})
    c.insert([{"_id": 7, "x": "accepted"}])
    c.find({})
    plan, = stable_client.ordinary([c.finish()])
    return plan


def registered(plan):
    if plan.name.startswith(collection_validation.PREFIX):
        return any(same_pattern(p, plan) for p in collection_validation.histories())
    return same_pattern(validation(), plan)


def native():
    c = Client("insert_concern_info")
    doc = {"_id": 8, "x": "stored"}
    insert(c, doc, concern=True)
    c.data[8] = doc
    c.find({})
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1},
             "data": {"failCommands": ["insert"], "writeConcernError": WC}}
    plan, = stable_client.ordinary([c.finish()])
    return server_faults.with_control(plan, SUITE, 1, 1, point, 0, 1, 1, shared=True, owner="client")
