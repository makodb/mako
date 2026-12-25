"""Matched API settings, ordinary projection cursors and a second request after close."""

from . import api_cursor_fields as trials, api_strict_fields as api, placement, stable_client
from .operator_trials import WIRE, failure
from .terms import Bind, Contains, History, Kind, Long, Ref, Step, ok, require


SUITE = "cursor-field-controls"
PREFIX = "api_more_control_"
DATA = "api.cursor_batches"
CLOSED = "api.cursor_exhausted"
CLIENT = "client.cursor_batches"
CONFIGS = {"plain": None, "version": {"version": "1"}, "relaxed": {"version": "1", "strict": False},
           "strict": api.CONFIG}
HANDLE = Ref("handle", Kind.LIVE_CURSOR)
ROWS = trials.ROWS
COLL = trials.COLL


def gone():
    return Contains({**failure(43).fields, "codeName": "CursorNotFound"}, ("cursor",))


def history(setting, field, size, *, driver):
    config = CONFIGS[setting]
    require(field is None or field in trials.FIELDS and setting != "strict", "control metadata")
    require(type(size) is int and size in (1, 3), "one row or all remaining rows")
    label = PREFIX + setting + "_" + (field or "none") + "_" + str(size)
    db = ("c_" if driver else "w_") + label.lower()
    ns = db + "." + COLL
    params = stable_client.api_fields(config).fields
    steps = []

    def issue(body, reply, rule=DATA):
        steps.append(Step((*WIRE, rule), {**body, **params, "$db": db}, reply))

    def batch(key, rows, handle):
        return ok(cursor=Contains({"ns": ns, key: rows, "id": handle}))

    issue({"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    find = {"find": COLL, "sort": {"_id": 1}}
    issue({**find, "batchSize": 1}, batch("firstBatch", ROWS[:1], Bind("handle", Kind.LIVE_CURSOR)))
    base = {"getMore": HANDLE, "collection": COLL, "batchSize": 3}
    metadata = {field: trials.FIELDS[field]} if field else {}
    first = {**base, "batchSize": size, **metadata}
    if size == 1:
        issue(first, batch("nextBatch", ROWS[1:2], HANDLE))
        issue(base, batch("nextBatch", ROWS[2:], Long(0)))
    else:
        issue(first, batch("nextBatch", ROWS[1:], Long(0)))
    issue(base, gone(), CLOSED)
    issue(find, placement.cursor(ROWS, ns))
    plan = History(label, tuple(steps))
    return api.configured(plan, CLIENT, config) if driver else plan


def histories(*, driver):
    for setting in CONFIGS:
        for field in (None, *trials.FIELDS):
            if setting == "strict" and field:
                continue
            for size in (1, 3):
                yield history(setting, field, size, driver=driver)


def independent(plan, index):
    # All requests use only the first, successfully checked cursor ID.
    offset = int(plan.name.startswith("driver-") and plan.steps[0].command is None)
    return 3 + offset <= index < len(plan.steps)
