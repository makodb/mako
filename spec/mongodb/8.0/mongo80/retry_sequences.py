"""Retryable write prose 3 and 6 and retryable read prose 4 and 5."""

from dataclasses import replace

from . import retry_writes, server_faults, stable_client
from .client import Client, ComparedCall
from .terms import Bind, Contains, Kind, Labels, Metric, Number, Ref, ok, require

WRITES = "retryable-writes/prose/errors"
READS = "retryable-reads/prose/errors"
SUITES = (WRITES, READS)
CHANGE = "client.fault_retry_change"
ORIGINAL = "client.fault_retry_original"
UNSET = "client.fault_retry_unset"
RELEASE = "client.fault_retry_message"
LATEST = "client.fault_retry_latest"
FIRST = "client.fault_retry_first"
MIXED = "client.fault_retry_mixed"
WRITE_LIMIT = "client.fault_retry_write_limit"
READ_LIMIT = "client.fault_retry_read_limit"

NO_WRITE = "NoWritesPerformed"
WRITE = "RetryableWriteError"
BUSY = "SystemOverloadedError"
RETRY = "RetryableError"
OVERLOAD = (RETRY, BUSY)


def labels(required):
    return Labels(required, tuple(x for x in (NO_WRITE, BUSY) if x not in required))


def point(name, code, required, *, acknowledgment=False, message=False, persistent=False):
    data = {"failCommands": [name], "errorLabels": list(required)}
    if acknowledgment:
        data["writeConcernError"] = {"code": code}
        if message:
            data["writeConcernError"]["errmsg"] = "Triggered by failpoint"
    else:
        data["errorCode"] = code
    return {"configureFailPoint": "failCommand", "mode": "alwaysOn" if persistent else {"times": 1},
            "data": data}


def notifications(name, sequence, concern):
    observed = []
    for i, (code, required) in enumerate(sequence):
        key = f"retrySequence{i}"
        observed.append({"phase": "started", "commandName": name, "requestId": Bind(key, Kind.INT64)})
        end = {"commandName": name, "requestId": Ref(key)}
        if i == 0 and concern is not None:
            reply = {"ok": Number(1), "n": Number(1, True), "writeConcernError": Contains(concern),
                     "errorLabels": labels(required)}
            end.update(phase="succeeded", reply=Contains(reply, ("writeErrors",)))
        else:
            failure = {"ok": Number(0), "code": code, "errmsg": Kind.NONEMPTY, "errorLabels": labels(required)}
            end.update(phase="failed", failure=Contains(failure))
        if i == 0:
            end.update(configured=True, controlReply=ok(count=Metric(Ref(server_faults.BASE, Kind.NONNEGATIVE), 1)))
        observed.append(end)
    return observed


def selected_error(sequence):
    # Preserve the last possibly performed write. With none, report the first error.
    return next((error for error in reversed(sequence) if NO_WRITE not in error[1]), sequence[0])


def program(suffix, rule, suite, index, case, first, later, *, acknowledgment=False, message=False):
    read = suite == READS
    require(not read or not acknowledgment, "only writes can have write concern failures")
    c = Client("retry_sequence_" + suffix)
    if read:
        c.find({})
    else:
        c.insert([{"_id": 1, "x": 1}])
        if not acknowledgment:
            c.data.clear()
    step = c.calls.pop()
    name = step.command
    count = 3 if BUSY in first[1] else 2
    sequence = (first,) + (later,) * (count - 1)
    initial = point(name, *first, acknowledgment=acknowledgment, message=message)
    second = point(name, *later, persistent=not acknowledgment)
    change = {"phase": "succeeded" if acknowledgment else "failed", "commandName": name, "command": second}
    request = {**step.request, "observeAttempts": True, "observeServerReplies": True, "afterAttempt": change}
    start, = step.expect.fields["events"]
    events = [retry_writes.attempt(start, i > 0, numbered=not read) for i in range(count)]
    code, required = sequence[-1] if read else selected_error(sequence)
    concern = initial["data"].get("writeConcernError")
    result = {"success": False, "events": events, "attemptEvents": notifications(name, sequence, concern)}
    if concern is not None:
        result.update(error=Contains({"code": code, "writeConcern": True}),
                      reply=Contains({"insertedCount": 1, "insertedId": 1, "writeConcernErrors": [Contains(concern)],
                                      "errorLabels": labels(required)}, ("writeErrors",)))
    else:
        result["error"] = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
        if read:
            result.update(rows=[], errorReply=Contains({"code": code, "errorLabels": labels(required)}))
        else:
            result["reply"] = Contains({"insertedCount": 0, "errorLabels": labels(required)},
                                       ("insertedId", "writeConcernErrors"))
    call = replace(step, request=request, rules=(CHANGE, rule, "client.monitor"), expect=Contains(result))
    if rule == ORIGINAL:
        # In the release C source a message-less error never populates bson_error_t.
        # The independent call cannot depend on bindings from preceding steps.
        callbacks = [dict(event) for event in result["attemptEvents"]]
        callbacks[1]["controlReply"] = ok(count=Kind.NONNEGATIVE)
        unset = Contains({"domain": "other", "code": 0, "message": "", "writeConcern": False})
        call = ComparedCall.alongside(call, UNSET, Contains({**result, "attemptEvents": callbacks, "error": unset}))
    c.calls.append(call)
    c.find({})
    plan, = stable_client.ordinary([replace(c.finish(), profile="replica", retry_writes=not read, retry_reads=read)])
    return server_faults.with_control(plan, suite, index, case, initial, 0, 1, count, shared=False, owner="client")


def histories():
    for i, (suffix, rule) in enumerate((("original", ORIGINAL), ("message", RELEASE))):
        yield program(suffix, rule, WRITES, 3, i, (91, (WRITE,)), (10107, (WRITE, NO_WRITE)),
                      acknowledgment=True, message=bool(i))
    plain = (91, OVERLOAD)
    none = (*OVERLOAD, NO_WRITE)
    yield program("latest", LATEST, WRITES, 6, 1, plain, (10107, OVERLOAD))
    yield program("first", FIRST, WRITES, 6, 2, (91, none), (10107, none))
    yield program("mixed", MIXED, WRITES, 6, 3, plain, (91, none))
    # The attempt-limit and backoff tests share the exact same server schedule.
    yield program("write_limit", WRITE_LIMIT, WRITES, 6, 4, plain, (91, (RETRY, WRITE)))
    yield program("read_limit", READ_LIMIT, READS, 4, 0, plain, (91, (RETRY,)))
