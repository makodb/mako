"""Run the topology-independent change stream examples through mongos."""

from dataclasses import replace

from . import replica, stable_client, stream_expired, stream_positions, stream_split, watch_failures
from .stream_client import WatchClient
from .terms import Bind, Elements, Kind, Ref, same_pattern

PREFIX = "driver-stream_routed_"
PAGE = "client.stream_routed_page"
EXPIRED = "client.stream_routed_resume"
SPLIT = "client.stream_routed_split"
REMOVED = "client.stream_routed_removed"
FATAL = "client.stream_routed_fatal"
AWAIT = "client.stream_routed_wait"
RULES = (PAGE, EXPIRED, SPLIT, REMOVED, FATAL, AWAIT)


def awaiting(step):
    # mongoc_change_stream_next may report a clean empty batch before
    # delivering a queued event. Retain every continuation and its token.
    fields = step.expect.fields
    event = fields["events"][-1]
    command = event["command"]
    cursor = command.fields["getMore"]
    if type(cursor) is Bind:
        cursor = Ref(cursor.name)
        command = replace(command, fields={**command.fields, "getMore": cursor})
    batch = {"id": cursor, "ns": fields["batches"][-1]["ns"], "count": 0,
             "postBatchResumeToken": Kind.TOKEN}
    waiting = {"batch": batch, "continuation": {**event, "command": command},
               "cached": Kind.TOKEN, "sameToken": True}
    expected = replace(step.expect, fields={**fields, "pendingBatches": Elements(waiting)})
    return replace(step, rules=(*step.rules, AWAIT), expect=expected,
                   request={**step.request, "awaitRoutedEvent": True})


def routed(plan, rules):
    steps = []
    for step in plan.steps:
        extra = tuple(rules[key] for key in step.rules if key in rules)
        base = tuple(key for key in step.rules if key != stream_positions.PAGE)
        step = replace(step, rules=(*extra, *base))
        if step.command == "getMore" and step.request.get("observeStream") and step.expect.fields["success"]:
            step = awaiting(step)
        steps.append(step)
    return replace(plan, name=PREFIX + plan.name.removeprefix("driver-stream_"),
                   profile=replica.ROUTER, steps=tuple(steps))


def missing():
    c = WatchClient("token_removed")
    c.watch(watch_failures.REMOVE)
    c.insert([{"_id": 1}])
    c.stream("change_stream_next", REMOVED, success=False, absent=("event",),
             commands=[c.continuation(c.cursor)])
    watch_failures.status(c, FATAL, 280)
    c.check_token()
    return c.finish()


def histories():
    for plan in stream_positions.histories():
        yield routed(plan, {stream_positions.PAGE: PAGE})
    for plan in stream_expired.histories():
        yield routed(plan, {stream_expired.START: EXPIRED, stream_expired.RESUME: EXPIRED})
    for plan in stable_client.ordinary([missing(), *stream_split.clients()]):
        yield routed(plan, {"client.split": SPLIT})


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
