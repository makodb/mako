"""Paired transaction retry schedules from the convenient API prose tests."""

from dataclasses import replace

from . import callback_client, client_commit, server_faults, stable_client
from .client import Call
from .terms import Bag, Bind, Contains, DurationDifference, Kind, Long, Metric, Number, Ref, ok
from .transaction_client import TransactionClient


SUITE = "transactions-convenient-api/prose/backoff"
RULE = "client.fault_transaction_backoff"
RETRIES = 13
POINT = {"configureFailPoint": "failCommand", "mode": {"times": RETRIES},
         "data": {"failCommands": ["commitTransaction"], "errorCode": 251}}
FIRST = Ref("noBackoffMicros", Kind.POSITIVE_INT64)


def notifications(events, sample):
    pairs = []
    for i, event in enumerate(events):
        command = event["name"]
        key = f"request{sample}_{i}"
        pairs.append({"phase": "started", "commandName": command, "requestId": Bind(key, Kind.INT64)})
        end = {"phase": "succeeded", "commandName": command, "requestId": Ref(key)}
        if command == "insert":
            end["reply"] = ok(n=Number(1, True))
        elif i == len(events) - 1:
            end["reply"] = ok()
        else:
            failure = {"ok": Number(0), "code": 251, "codeName": "NoSuchTransaction",
                       "errorLabels": [client_commit.TRANSIENT]}
            end.update(phase="failed", failure=Contains(failure))
        pairs.append(end)
    return pairs


def sample(c, jitter):
    c.start(causalConsistency=False)
    count = Ref("entries" + str(jitter), Kind.NONNEGATIVE)
    c.calls.append(server_faults.control(POINT, Bind(count.name, count.kind), shared=False))
    offset = len(c.calls)
    for attempt in range(RETRIES + 1):
        c.begin(w=None)
        generated = Ref(f"id{jitter}_{attempt}", Kind.OBJECT_ID)
        document = {"_id": Bind(generated.name, generated.kind)}
        c.call("insert_one", {"document": {}}, ("client.oid",), [{"insert": c.collection, "documents": [document]}])
        c.complete(True)
    events = [event for step in c.calls[offset:] for event in step.expect.fields["events"]]
    del c.calls[offset:]
    request = {"api": callback_client.API, "collection": c.collection, "actions": ["return"] * (RETRIES + 1),
               "sessionJitter": jitter, "observeAttempts": True, "observeServerReplies": True}
    duration = (DurationDifference(FIRST, 2300000, 500000) if jitter else Bind(FIRST.name, FIRST.kind))
    fields = {"sessionMatches": True, "success": True, "attempts": RETRIES + 1, "reply": ok(),
              "events": events, "attemptEvents": notifications(events, jitter),
              "elapsedMicros": duration, "draws": RETRIES}
    c.calls.append(Call((RULE, "client.monitor"), "insert", request, Contains(fields, ("error",))))
    c.calls.append(server_faults.control(server_faults.OFF, Metric(count, RETRIES), shared=False))
    c.end()
    return {"_id": generated}


def pair():
    c = TransactionClient("paired_backoff", start=False)
    c.calls.append(server_faults.actor())
    setup = {"create": c.collection}
    c.call("write_command_with_opts", {"command": setup}, ("client.write_command",), [setup], reply=ok())
    committed = [sample(c, jitter) for jitter in (0, 1)]
    c.call("find_with_opts", {"filter": {}}, ("client.find", RULE),
           [{"find": c.collection, "filter": {}}], rows=Bag(committed))
    plan, = stable_client.ordinary([c.finish()])
    return server_faults.Native("native-" + plan.name, plan.steps, server_faults.PROFILE,
                                False, False, SUITE, 0, 0, "client")


def histories():
    return [pair()]


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE
