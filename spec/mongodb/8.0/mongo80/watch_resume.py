"""A declared getMore fault, one cached position and an independent writer."""

from dataclasses import replace

from . import streams, watch_failures, watch_programs, watch_scope
from .terms import Bind, Elements, IfPresent, Kind, Ref, fail, require


ERRORS = watch_failures.ERRORS
ALLOW = "-resume-allowlist"
LABELS = "-resume-errorLabels"
INDEX = {ERRORS: (3,), ALLOW: (0, 17), LABELS: tuple(i for i in range(18) if i != 12),
         watch_programs.BASE: (22,)}
CHECKOUT = (6, 7, 89, 91, 189, 262, 9001, 10107, 11600, 11602, 13435, 13436, 150, 234, 133)
LABEL = "ResumableChangeStreamError"
FAULT = "client.watch_fault"
REOPEN = "client.watch_reopen"
STOP = "client.watch_terminal"
STATUS = "client.watch_terminal_status"
SERIES = "client.watch_series"
RULES = frozenset((FAULT, REOPEN, STOP, STATUS, SERIES))


def action(fault):
    require(set(fault) == {"configureFailPoint", "data", "mode"} and fault["mode"] == {"times": 1}
            and type(fault["mode"]["times"]) is int, "single scheduled fault")
    data = fault["data"]
    code = data.get("errorCode")
    if fault["configureFailPoint"] == "failGetMoreAfterCursorCheckout":
        require(type(code) is int and code in CHECKOUT and data == {"errorCode": code, "closeConnection": False},
                "reviewed 8.0 checkout profile")
        # The relay exercises the labeled response profile. Server-side
        # generation of this label is a separate, open obligation.
        labels = [LABEL]
    else:
        require(fault["configureFailPoint"] == "failCommand" and data.get("failCommands") == ["getMore"],
                "only getMore can be interrupted")
        if data.get("closeConnection") is True:
            require(set(data) == {"failCommands", "closeConnection"}, "single close action")
            return "close"
        labels = data.get("errorLabels", [])
        require(data.get("closeConnection") is False and type(code) is int and code in (43, 50, 6, 216)
                and set(data) <= {"failCommands", "errorCode", "errorLabels", "closeConnection"}
                and labels in ([], [LABEL]), "explicit getMore error")
    error = {"ok": 0, "code": code, "errmsg": "declared watch fault"}
    if labels:
        error["errorLabels"] = labels
    return {"error": error}


def resumable(injection):
    if injection == "close":
        return True
    reply = injection["error"]
    return reply["code"] == 43 or LABEL in reply.get("errorLabels", [])


def reopen(c):
    close = c.command({"killCursors": c.collection, "cursors": [c.cursor], "lsid": {"id": c.lsid}})
    options = {"batchSize": c.batch_size} if c.batch_size else {}
    opening = c.command({"aggregate": c.collection, "cursor": options, "lsid": {"id": c.lsid},
                         "pipeline": [{"$changeStream": {"resumeAfter": c.token}}]},
                        ("maxAwaitTimeMS", "maxTimeMS"))
    return [c.continuation(c.cursor), IfPresent(close), opening]


def insert_event(c, document):
    ns = {"db": "contract", "coll": c.collection}
    change = streams.Change("insert", document["_id"], None, document)
    expected = streams.event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME)
    return replace(expected, fields={**expected.fields, "ns": ns})


def interrupted(c, injection, document, serial=1):
    c.offsets.append(len(c.calls))
    first = c.continuation(c.cursor)
    if not resumable(injection):
        code = injection["error"]["code"]
        c.stream("change_stream_next", FAULT, extra_rules=(STOP,), request={"watchFault": injection},
                 commands=[first], success=False, absent=("event",), watchApplied=[injection])
        c.stream("change_stream_error_document", STATUS, hasError=True, code=code, domain="server",
                 message=Kind.NONEMPTY, reply=fail(code))
        c.check_token()
        return
    request = {"watchFault": injection, "observeResume": True}
    commands = reopen(c)
    c.cursor = Ref("resumedCursor" + str(serial), Kind.LIVE_CURSOR)
    c.token = Ref("resumedToken" + str(serial), Kind.TOKEN)
    prior = {"id": c.cursor, "ns": c.ns, "count": 0, "postBatchResumeToken": Kind.TOKEN}
    delivered = {**prior, "count": 1, "postBatchResumeToken": Bind(c.token.name, c.token.kind)}
    c.stream("change_stream_next", FAULT, extra_rules=(REOPEN,), request=request,
             commands=commands, watchApplied=[injection],
             resumedCursor=Bind(c.cursor.name, c.cursor.kind),
             emptyBatches=Elements({"batch": prior, "continuation": c.continuation(c.cursor)}),
             deliveredBatch=delivered, event=insert_event(c, document))
    c.status()
    c.check_token()


def series_actions(fault):
    require(fault == {"configureFailPoint": "failCommand", "mode": {"times": 2},
                      "data": {"failCommands": ["getMore"], "closeConnection": True}}
            and type(fault["mode"]["times"]) is int and fault["data"]["closeConnection"] is True,
            "two consecutive continuation losses")
    return ["close"] * fault["mode"]["times"]


def consecutive(row):
    # The second failed getMore may occur within the first iteration or
    # after its document. The boundaries between iterations are independent
    # of the two successful resume boundaries.
    actions = series_actions(row["fault"])
    opening, *rest = row["steps"]
    require(opening == {"name": "createChangeStream", "actor": "collection0",
                        "arguments": {"pipeline": [], "batchSize": 1}}
            and type(opening["arguments"]["batchSize"]) is int and len(rest) == 6
            and rest[3:] == [{"name": "iterateUntilDocumentOrError", "actor": "changeStream0",
                              "arguments": {}}] * 3, "batch of one and three reads")
    c = watch_programs.Program(row)
    watch_scope.writer(c)
    c.offsets.append(len(c.calls))
    c.watch(batch_size=opening["arguments"]["batchSize"])
    actor = "globalCollection0"
    docs = []
    for i, op in enumerate(rest[:3]):
        require(op == {"name": "insertOne", "actor": actor, "arguments": op["arguments"]},
                "three independent writes")
        docs.append(watch_scope.insert(c, actor, op["arguments"], i))
    attempts = []
    for i in range(len(actions)):
        commands = reopen(c)
        c.cursor = Ref("reopened" + str(i), Kind.LIVE_CURSOR)
        c.token = Ref("position" + str(i), Kind.TOKEN)
        attempts.append({"events": commands,
                         "batch": {"id": Bind(c.cursor.name, c.cursor.kind), "ns": c.ns,
                                   "postBatchResumeToken": Bind(c.token.name, c.token.kind)}})
    tail = {"events": [c.continuation(c.cursor)],
            "batch": {"id": c.cursor, "ns": c.ns, "postBatchResumeToken": Kind.TOKEN}}
    for i, doc in enumerate(docs):
        c.offsets.append(len(c.calls))
        request = {"observeResume": True, "watchSeries": True}
        if not i:
            request["watchFault"] = actions
        trace = {} if i + 1 < len(docs) else {
            "watchApplied": actions, "reopens": attempts, "tail": Elements(tail, minimum=1)}
        c.token = Ref("delivered" + str(i), Kind.TOKEN)
        c.stream("change_stream_next", SERIES, request=request, event=insert_event(c, doc),
                 priorCounts=Elements(0), lastCount=1, position=Bind(c.token.name, c.token.kind), **trace)
        c.status()
        c.check_token()
    return watch_scope.readback(c, {actor: docs})


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "steps", "fault"} and type(row["testIndex"]) is int
            and row["testIndex"] in INDEX.get(row["suite"], ()), "published watch resumption")
    if row["suite"] == watch_programs.BASE:
        return consecutive(row)
    opening, insert, iteration = row["steps"]
    require(opening == {"name": "createChangeStream", "actor": "collection0", "arguments": {"pipeline": []}}
            and set(insert) == {"name", "actor", "arguments"} and insert["actor"] == "globalCollection0"
            and insert["name"] == "insertOne"
            and iteration == {"name": "iterateUntilDocumentOrError", "actor": "changeStream0", "arguments": {}},
            "one global insert on a collection watch")
    c = watch_programs.Program(row)
    watch_scope.writer(c)
    watch_scope.opening(c, [], "collection")
    doc = watch_scope.insert(c, insert["actor"], insert["arguments"], 0)
    interrupted(c, action(row["fault"]), doc)
    return watch_scope.readback(c, {insert["actor"]: [doc]})
