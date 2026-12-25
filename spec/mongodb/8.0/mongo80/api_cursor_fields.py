"""Strict getMore field rejection must preserve the original cursor and next batch."""

from . import api_strict_fields as api, placement
from .terms import Bind, Contains, History, Kind, Long, Ref, Timestamp, ok


SUITE = "strict-cursor-fields"
PREFIX = "api_cursor_field_"
TEST = "api.unstable_more"
CONTROL = "api.strict_more"
CLIENT = "client.strict_cursor"
FIELDS = {"term": Long(-1), "lastKnownCommittedOpTime": {"ts": Timestamp((1 << 32) + 1), "t": Long(1)}}
COLL = "items"
ROWS = [{"_id": n} for n in range(1, 4)]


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
    continued = api.command(CONTROL, db, more, ok(cursor=rest))
    read = api.command(CONTROL, db, body, placement.cursor(ROWS, ns))
    plan = History(label, (seed, opened, trial, continued, read))
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for path in FIELDS:
        yield history(path, driver=driver)


def independent(plan, index):
    # With a successful open the handle remains bound. The final find
    # is independent of the actual fate of that cursor.
    return (4 if plan.name.startswith("driver-") else 3) <= index < len(plan.steps)
