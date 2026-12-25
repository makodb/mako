"""Stable request types with non-type restrictions on ordinary clients."""

from . import api_strict_fields as api, catalog_declarations as catalog, child_sessions as child
from . import operator_trials, placement, prepared
from .terms import Contains, History, OneOf, Timestamp, fail, ok


SUITE = "stable-restrictions"
PREFIX = "api_stable_restricted_"
TEMP = "api.stable_temporary"
TIME = "api.stable_timestamp"
CLIENT = "client.stable_temporary"
STAMPS = {"timestamp": Timestamp(3 << 32 | 3), "zero": Timestamp(0), "number": 5, "omitted": None}


def temporary(flag, *, driver):
    label = PREFIX + ("enabled" if flag else "disabled")
    db = ("c_" if driver else "w_") + label
    create = {"create": catalog.NAME}
    absent = placement.cursor([], db + ".$cmd.listCollections")
    stored = Contains({"name": catalog.NAME, "type": "collection", "options": {}, "idIndex": catalog.index()})
    listed = placement.cursor([stored], db + ".$cmd.listCollections")
    empty = api.command(TEMP, db, {"listCollections": 1}, absent)
    steps = (empty, api.command(TEMP, db, {**create, "temp": flag}, operator_trials.failure(None)),
             empty, api.command(TEMP, db, create, ok()), api.command(TEMP, db, {"listCollections": 1}, listed))
    plan = History(label, steps)
    return api.monitored(plan, CLIENT) if driver else plan


def timestamp(label):
    value = STAMPS[label]
    db = PREFIX + label
    # This transaction is deliberately never prepared. It has the
    # same strict API settings on all statements and termination.
    steps = [child.start()]

    def issue(body, result, database=db):
        steps.append(api.command(TIME, database, body, result))

    def read(visible, *, inside=False):
        fields = prepared.FIELDS if inside else {}
        docs = [child.DOC] if visible else []
        issue({"find": child.COLL, **fields}, placement.cursor(docs, db + "." + child.COLL))

    issue({"create": child.COLL}, ok())
    issue({"insert": child.COLL, "documents": [child.DOC], **prepared.FIELDS, "startTransaction": True}, ok(n=1))
    read(False)
    read(True, inside=True)
    commit = {"commitTransaction": 1, **prepared.FIELDS}
    if value is None:
        issue(commit, ok(), "admin")
    else:
        code = 14 if type(value) is int else 72
        issue({**commit, "commitTimestamp": value}, operator_trials.failure(code), "admin")
        issue({"abortTransaction": 1, **prepared.FIELDS}, OneOf((ok(), fail(251))), "admin")
    read(value is None)
    issue({"endSessions": [prepared.IDENTITY]}, ok(), "admin")
    return History(db, tuple(steps), profile="replica")


def histories(*, driver):
    for flag in (True, False):
        yield temporary(flag, driver=driver)
    if not driver:
        for label in STAMPS:
            yield timestamp(label)


def independent(plan, index):
    if plan.name.endswith(("_enabled", "_disabled")):
        return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
    # All commands after the write use the fixed transaction number
    # and already bound parent ID. Check cleanup even on a bad reply.
    return 4 <= index < len(plan.steps)
