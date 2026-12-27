"""Three transaction retry deadlines with the pinned C timeout fixture."""

from . import callback_client, client_commit, server_faults, stable_client
from .client import Call
from .terms import Bind, Contains, ElapsedMillis, Kind, Long, Number, Ref, ok, require
from .transaction_client import TransactionClient


SUITE = "transactions-convenient-api/prose/timeout"
CALLBACK = "client.fault_callback_deadline"
UNKNOWN = "client.fault_commit_uncertain_deadline"
TRANSIENT = "client.fault_commit_transient_deadline"
CASES = ((CALLBACK, "callback", client_commit.TRANSIENT),
         (UNKNOWN, "unknown", client_commit.UNCERTAIN),
         (TRANSIENT, "transient", client_commit.TRANSIENT))
LIMIT = 10
BLOCK = 100


def history(case):
    require(case in CASES, "transaction callback or commit timeout")
    rule, name, label = case
    callback = rule == CALLBACK
    c = TransactionClient("timeout_" + name, start=False)
    setup = {"create": c.collection}
    c.call("write_command_with_opts", {"command": setup}, ("client.write_command",), [setup], reply=ok())
    c.start(causalConsistency=False)
    offset = len(c.calls)
    c.begin(w=None)
    c.insert([{"_id": 1}])
    c.complete(not callback)
    events = [e for s in c.calls[offset:] for e in s.expect.fields["events"]]
    del c.calls[offset:]
    data = {"blockConnection": True, "blockTimeMS": BLOCK,
            "failCommands": ["insert" if callback else "commitTransaction"]}
    if callback:
        reply = {"rejected": 1, "errorLabels": [label]}
        error = {"application": True, "code": 1, "message": "callback requested failure"}
    else:
        data.update(errorCode=251, errorLabels=[label])
        reply = Contains({"ok": Number(0), "code": 251, "codeName": "NoSuchTransaction",
                          "errorLabels": [label], "errmsg": Kind.NONEMPTY})
        error = {"application": False, "code": 251, "message": Kind.NONEMPTY}
    request = {"api": callback_client.API, "collection": c.collection,
               "actions": ["retry" if callback else "return"], "shortTransactionLimit": True,
               "observeAttempts": True, "observeServerReplies": True}
    attempts = []
    for i, event in enumerate(events):
        key = "attempt" + str(i)
        attempts.append({"phase": "started", "commandName": event["name"], "requestId": Bind(key, Kind.INT64)})
        failed = i == 1 and not callback
        end = {"phase": "failed" if failed else "succeeded", "commandName": event["name"], "requestId": Ref(key)}
        if failed:
            end["failure"] = reply
        else:
            end["reply"] = ok() if i else ok(n=Number(1, True))
        attempts.append(end)
    result = {"success": False, "events": events, "attemptEvents": attempts, "attempts": 1,
              "sessionMatches": True, "reply": reply, "error": Contains(error),
              "limitMS": Long(LIMIT), "elapsedMS": ElapsedMillis(LIMIT)}
    c.calls.append(Call((rule, "client.monitor"), "insert", request, Contains(result)))
    c.inspect()
    c.end()
    # A failed commit may leave an open transaction on the server. Only
    # the absence of a visible document is asserted by this independent read.
    c.call("find_with_opts", {"filter": {}}, ("client.find", rule),
           [{"find": c.collection, "filter": {}}], rows=[])
    plan, = stable_client.ordinary([c.finish()])
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": data}
    return server_faults.with_control(plan, SUITE, CASES.index(case), 0, point, offset, offset + 1, 1,
                                      shared=False, owner="client")


def histories():
    return [history(case) for case in CASES]


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE
