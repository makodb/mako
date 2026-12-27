"""Finite application callbacks on an explicit session in a replica set."""

from .client import Call
from .stable_client import ordinary
from .terms import Contains, Kind, ok, require
from .transaction_client import TransactionClient


API = "mongoc_client_session_with_transaction"
PROGRAMS = (
    ("return",), ("abort",), ("commit",), ("reject",), ("uncertain",),
    ("retry", "return"), ("retry", "retry", "return"), ("retry", "reject"),
    ("refuse",),
)


def history(program):
    require(program in PROGRAMS, "closed callback program")
    c = TransactionClient("callback_" + "_".join(program))
    c.insert([{"_id": 0}])
    options = {"level": "snapshot", "w": 1, "maxCommitTimeMS": 20000}
    rules = ["client.callback", "client.monitor"]
    offset = len(c.calls)
    error = None
    if program == ("refuse",):
        options["w"] = 0
        c.begin(w=0)
        attempts, reply = 0, {}
        rules = ["client.callback_refuse"]
        error = Contains({"invalidState": True, "message": Kind.NONEMPTY})
    else:
        for attempts, action in enumerate(program, start=1):
            c.begin(level=options["level"], w=options["w"], max_commit=options["maxCommitTimeMS"])
            c.insert([{"_id": attempts}])
            c.complete(action in ("return", "commit", "uncertain"))
        if "retry" in program:
            rules.append("client.callback_restart")
        if action in ("reject", "uncertain"):
            rules.append("client.callback_failure")
            error = Contains({"application": True, "code": 1, "message": "callback requested failure"})
            reply = {"rejected": attempts}
            if action == "uncertain":
                reply["errorLabels"] = ["UnknownTransactionCommitResult"]
        else:
            reply = {} if action == "abort" else ok()

    events = [event for call in c.calls[offset:] for event in call.expect.fields["events"]]
    del c.calls[offset:]
    request = {"api": API, "collection": c.collection, "actions": list(program), **options}
    result = {"events": events, "success": error is None, "attempts": attempts,
              "sessionMatches": True, "reply": reply}
    if error:
        result["error"] = error
    c.calls.append(Call(tuple(rules), "insert" if events else None, request,
                        Contains(result, () if error else ("error",))))
    c.inspect()
    c.find({}, sort={"_id": 1})
    c.end()
    return c.finish()


def histories():
    return list(ordinary(history(program) for program in PROGRAMS))
