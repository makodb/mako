"""Client-side rejections before the first operation can be packed."""

from . import bulk_counts, stable_client
from .client import Call, Client, ClientHistory
from .terms import BulkOversize, Contains, Kind, same_pattern

PREFIX = "driver-bulk-oversize-"
RULE = "client.bulk_no_room"


def history(field):
    token = BulkOversize(field)
    coll = "bulk_oversize_" + field
    ns = "contract." + coll
    item = {"namespace": token if field == "namespace" else ns,
            "document": {"a": token if field == "document" else "b"}}
    req = {"api": "mongoc_bulkwrite_execute", "models": [{"insertOne": item}]}
    error = Contains({"topLevelError": True, "invalidArgument": True, "domain": "command", "code": Kind.POSITIVE,
                      "message": Kind.NONEMPTY, "errorReply": {}, "writeErrors": {}, "writeConcernErrors": {}})
    call = Call((RULE,), None, req, Contains({"success": False, "events": [], "exception": error}, ("result",)))
    c = Client(coll)
    c.collection = coll
    c.find({}, sort={"_id": 1})
    c.insert([{"_id": 9, "a": "b"}])
    c.find({}, sort={"_id": 1})
    return ClientHistory(PREFIX + field, (bulk_counts.hello(), call, *c.calls))


def clients():
    yield history("document")
    yield history("namespace")


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
