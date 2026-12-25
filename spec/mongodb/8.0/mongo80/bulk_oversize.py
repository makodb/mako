"""A model that cannot fit on its own, first or after one full batch."""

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


def late(field):
    """A valid full prefix followed by a model that cannot fit on its own."""
    from .terms import BulkGenerated, Long, Number, ok
    n = bulk_counts.MAX
    coll = "bulk_late_" + field
    ns = "contract." + coll
    first = {"insertOne": {"namespace": ns, "document": {"a": "b"}}}
    token = BulkOversize(field)
    tail = {"insertOne": {"namespace": token if field == "namespace" else ns,
                          "document": {"a": token if field == "document" else "b"}}}
    req = {"api": "mongoc_bulkwrite_execute", "models": [first, tail], "repeatPrefix": n,
           "observeOperation": True}
    event = bulk_counts.event(ns, BulkGenerated(n), True)
    result = {"insertedCount": Long(n), "matchedCount": Long(0), "modifiedCount": Long(0),
              "upsertedCount": Long(0), "deletedCount": Long(0)}
    error = Contains({"topLevelError": True, "invalidArgument": True, "domain": "command", "code": Kind.POSITIVE,
                      "message": Kind.NONEMPTY, "errorReply": {}, "writeErrors": {}, "writeConcernErrors": {}})
    expected = Contains({"events": [event], "success": False, "exception": error, "result": result}, ("error",))
    call = Call(("client.bulk_late_size", "client.monitor"), "bulkWrite", req, expected)
    read = bulk_counts.command("client.bulk_late_prefix", "contract",
                               {"count": coll, "query": {"a": "b"}}, ok(n=Number(n, True)))
    return ClientHistory(PREFIX + "late-" + field, (bulk_counts.hello(), call, read))


def clients():
    yield history("document")
    yield history("namespace")
    yield late("document")
    yield late("namespace")


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
