"""One successful commit is acknowledged only on its second delivery."""

from dataclasses import replace

from . import stable_client
from .client import Call
from .session_client import SessionClient
from .terms import Contains, Number, ok
from .transaction_client import TransactionClient


NAME = "driver-txn_lost_commit"
LOSS = "client.txn_commit_loss"
OBSERVER = "client.txn_observer"


def history():
    writer = TransactionClient("lost_commit")
    reader = SessionClient(writer.name)
    writer.calls.append(Call((OBSERVER,), None, {"api": "mongoc_client_new", "clientSlot": 1},
                             Contains({"success": True, "events": []}, ("error",))))

    def observe(data):
        reader.data = data
        reader.find({}, sort={"_id": 1})
        call = reader.calls[-1]
        writer.calls.append(replace(call, request={**call.request, "clientSlot": 1},
                                    rules=(*call.rules, OBSERVER)))

    writer.insert([{"_id": 1, "n": 0}])
    writer.begin(level="snapshot", w=1, max_commit=20000)
    writer.update({"_id": 1}, {"$inc": {"n": 1}})
    writer.insert([{"_id": 2}])
    writer.find({}, sort={"_id": 1})
    observe(writer.before)

    # Both started events belong to one public call. Only the relay sees the
    # first server reply, so require that reply in addition to the C result.
    writer.complete(True)
    call = writer.calls.pop()
    first, = call.expect.fields["events"]
    body = first["command"]
    wc = {"w": "majority", "wtimeout": Number(10000, True)}
    retry = {**first, "command": replace(body, fields={**body.fields, "writeConcern": wc})}
    fields = {**call.expect.fields, "events": [first, retry], "interruptedReply": ok()}
    writer.calls.append(replace(call, request={**call.request, "dropReply": "commitTransaction"},
                                expect=replace(call.expect, fields=fields), rules=(*call.rules, LOSS)))
    writer.inspect()
    observe(writer.data)
    writer.end()
    return next(stable_client.ordinary([writer.finish()]))
