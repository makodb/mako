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


def opening_errors():
    yield continuation(True, 9)
    for ordered in (True, False):
        yield stop(ordered)
        yield continuation(ordered, 23)


def partial(concern):
    """A completed first batch followed by command error, or two concern errors."""
    from .bulk_failures import CONCERN
    n = bulk_counts.MAX
    number = 21 if concern else 18
    coll = f"bulk_partial_{number}"
    ns = "contract." + coll
    model = {"insertOne": {"namespace": ns, "document": {"a": "b"}}}
    request = {"api": "mongoc_bulkwrite_execute", "models": [model], "repeatModel": n + 1,
               "observeOperation": True, "observeServerReplies": True}
    events = [bulk_counts.event(ns, BulkGenerated(size), i == 0) for i, size in enumerate((n, 1))]

    def committed(size):
        fields = {"ok": Number(1), "nErrors": 0, "nInserted": size, "nMatched": 0, "nModified": 0,
                  "nUpserted": 0, "nDeleted": 0,
                  "cursor": Contains({"ns": "admin.$cmd.bulkWrite", "id": Long(0), "firstBatch": []})}
        if concern:
            fields["writeConcernError"] = Contains(CONCERN)
        return {"name": "bulkWrite", "reply": Contains(fields, () if concern else ("writeConcernError",))}

    data = {"failCommands": ["bulkWrite"]}
    replies = [committed(n)]
    if concern:
        data["writeConcernError"] = CONCERN
        mode, count, inserted = {"times": 2}, 2, n + 1
        issue = {"code": CONCERN["code"], "message": CONCERN["errmsg"], "details": {}}
        error = {"topLevelError": False, "writeErrors": {}, "writeConcernErrors": {"0": issue, "1": issue}}
        replies.append(committed(1))
        rule = "client.fault_bulk_concerns"
    else:
        data["errorCode"] = 8
        mode, count, inserted = {"skip": 1}, 1, n
        error = exception(8)
        rule = "client.fault_bulk_later"
    result = {"insertedCount": Long(inserted), "matchedCount": Long(0), "modifiedCount": Long(0),
              "upsertedCount": Long(0), "deletedCount": Long(0)}
    expected = Contains({"events": events, "success": False, "serverReplies": replies, "exception": error,
                         "result": result}, ("error",))
    call = Call((rule, "client.monitor"), "bulkWrite", request, expected)
    read = bulk_counts.command("client.fault_bulk_prefix", "contract", {"count": coll, "query": {"a": "b"}},
                               ok(n=Number(inserted, True)))
    plan = ClientHistory(PREFIX + str(number), (bulk_counts.hello(), call, read))
    ordinary, = stable_client.ordinary([plan])
    point = {"configureFailPoint": "failCommand", "mode": mode, "data": data}
    return server_faults.with_control(ordinary, SUITE, number, 1, point, 1, 2, count, shared=True, owner="client")


def histories():
    from . import bulk_duplicates
    yield from opening_errors()
    yield partial(False)
    yield bulk_duplicates.control()
    yield partial(True)
