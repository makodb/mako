"""Watch server selection before and after a real cursor interruption."""

from dataclasses import replace

from . import replica, stable_client, stream_expired, stream_positions, voters
from .stream_client import WatchClient
from .terms import Bind, IfPresent, Kind, Long, OneOf, Ref, fail, ok, same_pattern

PREFIX = "driver-stream_member_"
SEED = "client.stream_member_write"
OPEN = "client.stream_member_open"
KILL = "client.stream_member_kill"
RESUME = "client.stream_member_resume"
CLOSE = "client.stream_member_close"
RULES = (SEED, OPEN, KILL, RESUME, CLOSE)
OBSERVE = {"observeWatchTarget": True}
SECONDARY = OneOf((voters.MEMBERS["left"], voters.MEMBERS["right"]))


def member(secondary, label, *, opening=False):
    host = SECONDARY if secondary else voters.MEMBERS["primary"]
    if opening:
        return {"host": Bind(label + "Host", host) if secondary else host,
                "server": Bind(label + "Server", Kind.POSITIVE)}
    return {"host": Ref(label + "Host") if secondary else host,
            "server": Ref(label + "Server", Kind.POSITIVE)}


def write(c, doc):
    c.insert([doc])
    call = c.calls.pop()
    fields = call.expect.fields
    event, = fields["events"]
    command = event["command"]
    concern = {"writeConcern": {"w": 3, "wtimeout": Long(8000)}}
    started = {**event, "command": replace(command, fields={**command.fields, **concern})}
    request = {**call.request, "opts": concern}
    c.calls.append(replace(call, rules=(*call.rules, SEED), request=request,
                           expect=replace(call.expect, fields={**fields, "events": [started]})))


def targeted(call, rule, target, **opts):
    fields = call.expect.fields
    event, = fields["events"]
    request = {**call.request, **OBSERVE, **opts}
    return replace(call, rules=(*call.rules, rule), request=request,
                   expect=replace(call.expect, fields={**fields, "events": [{**event, **target}]}))


def history(secondary):
    c = WatchClient("member_" + ("secondary" if secondary else "primary"), seed=None)
    write(c, {"_id": 0})
    c.watch([stream_expired.TAIL], batch_size=0)
    owner = member(secondary, "initial")
    c.calls[-3] = targeted(c.calls[-3], OPEN, member(secondary, "initial", opening=True),
                           watchPreference="secondary" if secondary else "primary")

    old = c.cursor
    cmd = {"killCursors": c.collection, "cursors": [old]}
    request = {**OBSERVE, "collection": c.collection, "command": cmd, "opts": {"serverId": owner["server"]}}
    closed = ok(cursorsKilled=[old], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
    c.stream("collection_command_with_opts", KILL, request=request,
             commands=[{**c.command(cmd, ("serverId",)), **owner}], reply=closed)
    doc = {"_id": 1}
    write(c, doc)

    request_id = "lostRequest"
    first = {**c.continuation(old), **owner, "requestId": Bind(request_id, Kind.INT64)}
    cleanup = {**c.command({**cmd, "lsid": {"id": c.lsid}}), **owner}
    reopen = stream_expired.aggregate(c, "resumeAfter", c.token, c.lsid)
    target = member(secondary, "next")
    # The replacement cursor may live on either eligible secondary.
    c.cursor = Ref("newCursor")
    next_batch = c.continuation(Bind(c.cursor.name, Kind.LIVE_CURSOR, fresh=True))
    commands = [first, IfPresent(cleanup), {**reopen, **member(secondary, "next", opening=True)},
                {**next_batch, **target}]
    empty = {"id": c.cursor, "ns": c.ns, "count": 0, "postBatchResumeToken": Kind.TOKEN}
    c.stream("change_stream_next", RESUME, commands=commands,
             request={**OBSERVE, "observeStream": True, "observeCheckout": True},
             checkoutFailures=[{"requestId": Ref(request_id), "reply": fail(43)}],
             batches=[empty, *c.batch(c.cursor, 1)], event=stream_positions.inserted(c, doc, Kind.TOKEN))
    c.status()
    c.check_token()
    plan = c.finish()
    steps = list(plan.steps)
    steps[-2] = targeted(steps[-2], CLOSE, target)
    return replace(plan, steps=tuple(steps), profile=replica.VOTERS)


def histories():
    yield from stable_client.ordinary(history(secondary) for secondary in (False, True))


def registered(plan):
    return any(same_pattern(plan, p) for p in histories())
