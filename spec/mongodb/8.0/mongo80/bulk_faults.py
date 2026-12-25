"""MongoDB CRUD prose 9, 22 and 23 on a fresh private test server."""

from . import bulk_counts, bulk_pages, server_faults, stable_client
from .client import Call, ClientHistory
from .terms import Bind, BulkGenerated, Contains, Kind, Long, Number, OneOf, Ref, RepeatedText, fail, ok

SUITE = "crud/prose/bulkWrite"
PREFIX = "driver-prose_bulk_"
PAGES = "client.fault_bulk_pages"
STOP = "client.fault_bulk_stop"
INDEX = "firstReturnedUpdate"


def exception(code):
    return Contains({"topLevelError": True, "code": code, "message": Kind.NONEMPTY, "invalidArgument": False,
                     "errorReply": fail(code), "writeErrors": {}, "writeConcernErrors": {}})


def control(number, ordered, calls, name, code):
    request = {"configureFailPoint": "failCommand", "mode": {"times": 1},
               "data": {"failCommands": [name], "errorCode": code}}
    plan = ClientHistory(PREFIX + str(number) + "_" + str(int(ordered)), tuple(calls))
    annotated, = stable_client.ordinary([plan])
    start = 1 if number == 9 else 0
    return server_faults.with_control(annotated, SUITE, number, 1, request, start, 2, 1, shared=True, owner="client")


def continuation(ordered, number):
    # A complete statement can succeed before the client sees all its results.
    code = 8 if number == 9 else 2
    coll = f"bulk_fault_{number}_{int(ordered)}"
    ns = "contract." + coll
    keys = bulk_pages.KEYS
    if number == 23:
        keys += (RepeatedText("c", keys[0].size),)
    models = [{"updateOne": {"namespace": ns, **bulk_pages.upsert(k)}} for k in keys]
    request = {"api": "mongoc_bulkwrite_execute", "models": models, "verboseResults": True,
               "observeServerReplies": True}
    if number == 23:
        request["ordered"] = ordered
    operations = [{"update": 0, "multi": False, "filter": {"_id": k}, "upsert": True,
                   "updateMods": {"$set": {"x": 1}}} for k in keys]
    body = {"bulkWrite": 1, "ops": operations, "nsInfo": [{"ns": ns}], "ordered": ordered, "errorsOnly": False}
    live = Ref(bulk_pages.LIVE, Kind.LIVE_CURSOR)
    events = [{"name": name, "database": "admin", "command": Contains(cmd)}
              for name, cmd in (("bulkWrite", body), ("getMore", {"getMore": live, "collection": "$cmd.bulkWrite"}),
                                ("killCursors", {"killCursors": "$cmd.bulkWrite", "cursors": [live]}))]
    # For unordered execution, any one item can occupy the first page.
    # The public map and observed page must choose the same original index.
    indexes = (0,) if ordered else range(len(keys))
    rows = tuple(Contains({"idx": i, "ok": Number(1), "n": 1, "nModified": 0,
                           "upserted": {"_id": keys[i]}}, ("code", "errmsg")) for i in indexes)
    items = tuple({str(i): {"matchedCount": Long(1), "modifiedCount": Long(0), "upsertedId": keys[i]}}
                  for i in indexes)
    first = Contains({"ns": "admin.$cmd.bulkWrite", "id": Bind(live.name, live.kind),
                      "firstBatch": [rows[0] if ordered else OneOf(rows, agreement=INDEX)]})
    reply = ok(cursor=first, nUpserted=len(keys), nMatched=0, nModified=0, nInserted=0, nDeleted=0, nErrors=0)
    replies = [{"name": "bulkWrite", "reply": reply}, {"name": "killCursors", "reply": ok()}]
    result = {**bulk_pages.result(), "upsertedCount": Long(len(keys)),
              "updateResults": items[0] if ordered else OneOf(items, agreement=INDEX)}
    expect = Contains({"serverReplies": replies, "events": events, "result": result, "success": False,
                       "exception": exception(code)}, ("error",))
    call = Call((PAGES, "client.monitor"), "bulkWrite", request, expect)
    reads = [bulk_counts.command(bulk_pages.READ, "contract", {"count": coll, "query": {"_id": k, "x": 1}},
                                  ok(n=Number(1, True))) for k in keys]
    return control(number, ordered, [bulk_counts.hello(), call, *reads], "getMore", code)


def stop(ordered):
    coll = f"bulk_stop_{int(ordered)}"
    ns = "contract." + coll
    n = bulk_counts.MAX + 1
    model = {"insertOne": {"namespace": ns, "document": {"a": "b"}}}
    request = {"api": "mongoc_bulkwrite_execute", "models": [model], "repeatModel": n,
               "observeOperation": True, "ordered": ordered}
    first = bulk_counts.event(ns, BulkGenerated(bulk_counts.MAX), True, ordered=ordered)
    expected = Contains({"events": [first], "success": False, "exception": exception(2)}, ("result", "error"))
    call = Call((STOP, "client.monitor"), "bulkWrite", request, expected)
    read = bulk_counts.command("client.fault_bulk_empty", "contract", {"count": coll, "query": {"a": "b"}},
                               ok(n=Number(0, True)))
    return control(22, ordered, [bulk_counts.hello(), call, read], "bulkWrite", 2)


def histories():
    yield continuation(True, 9)
    for ordered in (True, False):
        yield stop(ordered)
        yield continuation(ordered, 23)
