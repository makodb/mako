"""Strict getMore field rejection must preserve the original cursor and next batch."""

from dataclasses import replace

from . import api_strict_fields as api, placement
from .client import ComparedCall
from .operator_trials import failure
from .terms import Bind, Contains, History, Kind, Long, Ref, SourceReview, Timestamp, ok, require


SUITE = "strict-cursor-fields"
PREFIX = "api_cursor_field_"
TEST = "api.unstable_more"
CONTROL = "api.strict_more"
CLIENT = "client.strict_cursor"
FIELDS = {"term": Long(-1), "lastKnownCommittedOpTime": {"ts": Timestamp((1 << 32) + 1), "t": Long(1)}}
COLL = "items"
ROWS = [{"_id": n} for n in range(1, 4)]


def gone():
    return Contains({**failure(43).fields, "codeName": "CursorNotFound"}, ("cursor",))


def independent_event(call):
    """A second predicate on one observation cannot consult the initial find."""
    if type(call) is not ComparedCall:
        return call
    reply = call.review.expect
    event, = reply.fields["events"]
    cmd = event["command"]
    require(call.command == "getMore" and cmd.fields["getMore"] == Ref("handle", Kind.LIVE_CURSOR),
            "cursor event with original ID")
    observed = replace(cmd, fields={**cmd.fields, "getMore": Kind.LIVE_CURSOR})
    separate = replace(reply, fields={**reply.fields, "events": [{**event, "command": observed}]})
    return replace(call, review=replace(call.review, expect=separate))


def history(path, *, driver):
    label = PREFIX + path
    db = ("c_" if driver else "w_") + label.lower()
    ns = db + "." + COLL
    seed = api.command(CONTROL, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    body = {"find": COLL, "sort": {"_id": 1}}
    first = Contains({"id": Bind("handle", Kind.LIVE_CURSOR), "ns": ns, "firstBatch": ROWS[:1]})
    opened = api.command(CONTROL, db, {**body, "batchSize": 1}, ok(cursor=first))
    more = {"getMore": Ref("handle", Kind.LIVE_CURSOR), "collection": COLL, "batchSize": 3}
    trial = api.excluded(TEST, db, {**more, path: FIELDS[path]})
    rest = Contains({"id": Long(0), "ns": ns, "nextBatch": ROWS[1:]})
    trial = replace(trial, review=SourceReview("api.more_admitted", ok(cursor=rest)))
    continued = api.command(CONTROL, db, more, ok(cursor=rest), SourceReview("api.more_closed", gone()))
    read = api.command(CONTROL, db, body, placement.cursor(ROWS, ns))
    plan = History(label, (seed, opened, trial, continued, read))
    if not driver:
        return plan
    client = api.monitored(plan, CLIENT, "client.more_admitted")
    return replace(client, steps=tuple(independent_event(call) for call in client.steps))


def histories(*, driver):
    for path in FIELDS:
        yield history(path, driver=driver)


def independent(plan, index):
    # With a successful open the handle remains bound. The final find
    # is independent of the actual fate of that cursor.
    return (4 if plan.name.startswith("driver-") else 3) <= index < len(plan.steps)
