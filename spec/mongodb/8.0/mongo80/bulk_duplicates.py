"""Repeated duplicate key writes across the operation count boundary."""

from . import bulk_counts, stable_client
from .client import Call, Client, ClientHistory
from .terms import Contains, DuplicateErrors, DuplicateInserts, IfPresent, Kind, Long, Number, ok, same_pattern

PREFIX = "driver-bulk-duplicate-"
RULE = "client.bulk_duplicates"
FAULT = "client.fault_bulk_duplicates"


def bulk(coll, *, ordered, fail_last=False):
    # The seeded variant rejects every item. On an initially empty
    # collection one operation succeeds before the last command fails.
    n = bulk_counts.MAX
    ns = "contract." + coll
    model = {"insertOne": {"namespace": ns, "document": {"_id": 1}}}
    req = {"api": "mongoc_bulkwrite_execute", "models": [model], "repeatModel": n + 1,
           "ordered": ordered, "observeOperation": True}
    first = bulk_counts.event(ns, DuplicateInserts(n), True, ordered=ordered)
    events = [first]
    if not ordered:
        # Command errors are not cursor items. The number of reply
        # bytes occupied by the item messages can affect pagination.
        more = {"name": "getMore", "database": "admin", "operationId": Kind.INT64,
                "command": Contains({"getMore": Kind.LIVE_CURSOR, "collection": "$cmd.bulkWrite"})}
        events.extend((IfPresent(more), bulk_counts.event(ns, DuplicateInserts(1), False, ordered=False)))
    fields = {"events": events, "success": False}
    if fail_last:
        from .bulk_faults import exception
        top = exception(8)
        fields["exception"] = Contains({**top.fields, "writeErrors": DuplicateErrors(n, 1)})
        fields["result"] = {"insertedCount": Long(1), "matchedCount": Long(0), "modifiedCount": Long(0),
                            "upsertedCount": Long(0), "deletedCount": Long(0)}
    else:
        fields["exception"] = {"topLevelError": False, "writeConcernErrors": {},
                               "writeErrors": DuplicateErrors(1 if ordered else n + 1, 0)}
    expect = Contains(fields, ("error",) if fail_last else ("error", "result"))
    return Call((FAULT if fail_last else RULE, "client.monitor"), "bulkWrite", req, expect)


def clients():
    for ordered in (True, False):
        c = Client("bulk_duplicate_" + str(int(ordered)))
        c.calls.append(bulk_counts.hello())
        c.insert([{"_id": 1}])
        c.calls.append(bulk(c.collection, ordered=ordered))
        c.find({}, sort={"_id": 1})
        yield ClientHistory(PREFIX + str(int(ordered)), tuple(c.calls))


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))


def control():
    from . import bulk_faults, server_faults
    coll = "bulk_duplicates_later"
    call = bulk(coll, ordered=False, fail_last=True)
    read = bulk_counts.command("client.fault_bulk_single", "contract", {"count": coll, "query": {"_id": 1}},
                               ok(n=Number(1, True)))
    candidate = ClientHistory(bulk_faults.PREFIX + "20", (bulk_counts.hello(), call, read))
    plan, = stable_client.ordinary([candidate])
    point = {"configureFailPoint": "failCommand", "mode": {"skip": 1},
             "data": {"failCommands": ["bulkWrite"], "errorCode": 8}}
    return server_faults.with_control(plan, bulk_faults.SUITE, 20, 1, point, 1, 2, 1, shared=True, owner="client")
