"""Retryable read prose 3.1 through 3.3 on three voting data members."""

from dataclasses import replace

from . import replica, retry_sequences, server_faults, stable_client, stream_members, voters
from .causal import Clock
from .session_client import SessionClient
from .terms import Bind, Contains, DifferentFrom, Kind, Long, Number, Ref, TimeFloor, ok, same_pattern

SUITE = "retryable-reads/prose/primaryPreferred"
PREFIX = "native-driver-retry_member_"
SEED = "client.fault_retry_member_write"
SECONDARY = "client.fault_retry_member_other"
ORDINARY = "client.fault_retry_member_ordinary"
DEFAULT = "client.fault_retry_member_default"
ENABLED = "client.fault_retry_member_enabled"
CASES = ((SECONDARY, "other", True, True), (ORDINARY, "ordinary", False, None),
         (DEFAULT, "default", True, None), (ENABLED, "enabled", False, True))


def observed(other, labels, doc):
    result = []
    for i in range(2):
        request = f"memberRequest{i}"
        host = stream_members.SECONDARY if i and other else voters.MEMBERS["primary"]
        initial = Ref("firstMember", Kind.POSITIVE)
        server = (Bind("firstMember", Kind.POSITIVE) if not i else
                  Bind("nextMember", DifferentFrom(initial)) if other else initial)
        base = {"commandName": "find"}
        result.append({**base, "phase": "started", "requestId": Bind(request, Kind.INT64),
                       "host": Bind("retryHost", host) if i else host, "server": server})
        event = {**base, "requestId": Ref(request), "host": Ref("retryHost") if i else host,
                 "server": Ref("nextMember") if i and other else initial}
        if i:
            event.update(phase="succeeded", reply=ok(cursor=Contains({"firstBatch": [doc], "id": Long(0)})))
        else:
            event.update(phase="failed", failure=Contains({"ok": Number(0), "code": 6,
                                                          "errorLabels": retry_sequences.labels(labels)}))
        result.append(event)
    return result


def history(position):
    rule, name, overload, option = CASES[position - 1]
    c = SessionClient("retry_member_" + name)
    c.start(causalConsistency=True)
    clock = Clock()
    doc = {"_id": 1, "x": 1}
    stream_members.write(c, doc)
    seed = c.calls.pop()
    c.calls.append(replace(seed, rules=(SEED, "client.monitor"), request={**seed.request, "observeTimes": True},
                           expect=replace(seed.expect, fields={**seed.expect.fields, "clocks": [clock.observe()]})))
    c.method("session_get_operation_time", "client.operation_time", operationTime=clock.operation)
    index = len(c.calls)
    c.find({})
    call = c.calls.pop()
    start, = call.expect.fields["events"]
    events = []
    for floor in (clock.operation, TimeFloor(clock.operation)):
        command = start["command"]
        data = {**command.fields, "readConcern": Contains({"afterClusterTime": floor})}
        events.append({**start, "command": replace(command, fields=data,
                                                  absent=(*command.absent, "autocommit", "startTransaction"))})
    labels = retry_sequences.OVERLOAD if overload else (retry_sequences.RETRY,)
    expected = {**call.expect.fields, "events": events,
                "attemptEvents": observed(overload and option is True, labels, doc)}
    request = {**call.request, "observeAttempts": True, "observeAttemptMembers": True, "observeServerReplies": True}
    c.calls.append(replace(call, rules=(rule, "client.monitor"), request=request, expect=Contains(
        expected, ("error", "errorReply"))))
    c.end()
    plan = replace(c.finish(), retry_reads=True)
    point = retry_sequences.point("find", 6, labels)
    native = server_faults.with_control(plan, SUITE, 3, position, point, index, index + 1, 1,
                                         shared=True, owner="client")
    return replace(native, profile=replica.VOTERS)


def histories():
    yield from stable_client.ordinary(history(i) for i in range(1, len(CASES) + 1))


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE


def registered(plan):
    return selected(plan) and any(same_pattern(plan, p) for p in histories())


def options(plan):
    if not registered(plan):
        raise ValueError("unregistered member retry schedule")
    option = CASES[plan.position - 1][-1]
    return "&readPreference=primaryPreferred" + ("&enableOverloadRetargeting=true" if option else "")
