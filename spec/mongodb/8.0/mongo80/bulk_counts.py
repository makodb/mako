"""Public CRUD prose test 3, at the advertised write count limit."""

from . import stable_client
from .client import Call, ClientHistory
from .terms import Bind, BulkGenerated, Contains, Kind, Long, Number, Ref, ok, same_pattern

MAX = 100_000
PREFIX = "driver-bulk-count-"
CHECK = "client.bulk_profile"
SPLIT = "client.bulk_count"
STORED = "client.bulk_count_read"


def command(rule, database, body, reply):
    name = next(iter(body))
    request = {"api": "mongoc_database_command_simple", "database": database, "command": body}
    event = {"name": name, "database": database, "command": Contains(body)}
    return Call((rule, "client.monitor"), name, request,
                Contains({"events": [event], "reply": reply, "success": True}, ("error",)))


def hello():
    reply = ok(maxWriteBatchSize=Number(MAX, True), maxBsonObjectSize=Number(16 * 1024 * 1024, True),
               maxMessageSizeBytes=Number(48_000_000, True), maxWireVersion=Number(25, True))
    return command(CHECK, "admin", {"hello": 1}, reply)


def event(ns, ops, first, *, ordered=True):
    fields = {"bulkWrite": 1, "ordered": ordered, "errorsOnly": True, "ops": ops, "nsInfo": [{"ns": ns}]}
    operation = Bind("logicalWrite", Kind.INT64) if first else Ref("logicalWrite", Kind.INT64)
    return {"name": "bulkWrite", "database": "admin", "command": Contains(fields), "operationId": operation}


def history(n):
    coll = f"bulk_count_{n}"
    ns = "contract." + coll
    item = {"insertOne": {"namespace": ns, "document": {"a": "b"}}}
    req = {"api": "mongoc_bulkwrite_execute", "models": [item], "repeatModel": n, "observeOperation": True}
    events = [event(ns, BulkGenerated(min(n - i, MAX)), i == 0) for i in range(0, n, MAX)]
    result = {"insertedCount": Long(n), "matchedCount": Long(0), "modifiedCount": Long(0),
              "upsertedCount": Long(0), "deletedCount": Long(0)}
    expect = Contains({"events": events, "success": True, "result": result}, ("error", "exception"))
    bulk = Call((SPLIT, "client.monitor", "client.bulk_counts"), "bulkWrite", req, expect)
    count = command(STORED, "contract", {"count": coll, "query": {"a": "b"}}, ok(n=Number(n, True)))
    return ClientHistory(PREFIX + str(n), (hello(), bulk, count))


def clients():
    for n in (MAX, MAX + 1):
        yield history(n)


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
