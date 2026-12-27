"""Numbered client backpressure examples with native MongoDB controls."""

from dataclasses import replace

from . import overload, retry_sequences, retry_writes, server_faults, stable_client
from .client import Client
from .terms import Bind, Contains, Kind, Number, OrderedDocument, Ref, require

SUITE = "client-backpressure/prose"
LIMIT = "client.fault_adaptive_default"
SINGLE = "client.fault_adaptive_one"
OFF = "client.fault_adaptive_zero"
INSERT = "client.fault_adaptive_insert"
LABELS = (retry_sequences.BUSY, retry_sequences.RETRY)
CASES = ((3, "default", None, LIMIT), (4, "one", 1, SINGLE), (4, "zero", 0, OFF))


def operation(c, rule, retries, *, suffix=""):
    write = rule == INSERT
    code = 2 if write else 462
    if write:
        doc = {"a": 1}
        identifier = Ref("autoId" + suffix, Kind.OBJECT_ID)
        sent = OrderedDocument({"_id": Bind(identifier.name, identifier.kind), **doc})
        c.call("insert_one", {"document": doc}, ("client.oid",),
               [{"insert": c.collection, "documents": [sent]}])
    else:
        c.find({})
    step = c.calls.pop()
    first, = step.expect.fields["events"]
    events = []
    for i in range(1 + retries):
        start = first
        if i and write:
            cmd = first["command"]
            repeated = OrderedDocument({"_id": identifier, **doc})
            start = {**first, "command": replace(cmd, fields={**cmd.fields, "documents": [repeated]})}
        events.append(retry_writes.attempt(start, i > 0, numbered=write, suffix=suffix))
    labels = retry_sequences.labels(LABELS)
    failed = {"ok": Number(0), "code": code, "errmsg": Kind.NONEMPTY, "errorLabels": labels}
    callbacks = overload.notifications(events, [{"error": failed}] * len(events))
    for item in callbacks:
        key = item["requestId"]
        item["requestId"] = replace(key, name=key.name + suffix)
    fields = {"success": False, "error": Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY}),
              "events": events, "attemptEvents": callbacks}
    if write:
        fields["reply"] = Contains({"insertedCount": 0, "errorLabels": labels}, ("insertedId", "writeConcernErrors"))
    else:
        fields.update(rows=[], errorReply=Contains({"code": code, "errorLabels": labels}))
    req = {**step.request, "observeAttempts": True, "observeServerReplies": True}
    c.calls.append(replace(step, rules=(rule, "client.monitor"), request=req, expect=Contains(fields)))


def histories():
    c = Client("adaptive_insert")
    for suffix in ("A", "B"):
        operation(c, INSERT, 2, suffix=suffix)
    c.find({})
    plan, = stable_client.ordinary([replace(c.finish(), profile="replica", retry_writes=True)])
    point = retry_sequences.point("insert", 2, LABELS, persistent=True)
    yield server_faults.with_control(plan, SUITE, 1, 0, point, 0, 2, 6, shared=False, owner="client")
    for position, (n, name, limit, rule) in enumerate(CASES):
        c = Client("adaptive_find_" + name)
        retries = 2 if limit is None else limit
        operation(c, rule, retries)
        c.find({})
        plan, = stable_client.ordinary([replace(c.finish(), profile="replica", retry_reads=True)])
        point = retry_sequences.point("find", 462, LABELS, persistent=True)
        yield server_faults.with_control(plan, SUITE, n, position, point, 0, 1, 1 + retries, shared=False, owner="client")


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE


def options(plan):
    require(selected(plan) and plan in histories(), "unknown adaptive retry case")
    limit = None if plan.index == 1 else CASES[plan.position][2]
    return "" if limit is None else f"&maxAdaptiveRetries={limit}"
