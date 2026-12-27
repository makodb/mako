"""Strict version-one requests carrying shared application and transaction arguments."""

from dataclasses import replace

from . import api_continuations, api_strict_fields as api, child_sessions as child, placement
from . import replica, request_metadata as metadata, retry_receipts as receipts, stable, stable_client
from .terms import Contains, History, Long, ok


SUITE = "stable-shared-options"
PREFIX = "api_stable_shared_"
OPTIONS = "api.stable_arguments"
CLOCK = "api.stable_clock"
RECEIPT = "api.stable_statement"
CONCERN = "api.stable_concern"
CLIENT = "client.stable_arguments"
PREFERENCES = ("primary", "primaryPreferred", "secondaryPreferred", "nearest")


def application(mode, deprecated, *, driver):
    label = PREFIX + mode + ("_on" if deprecated else "_off")
    db = ("c_" if driver else "w_") + label.lower()
    config = {**api.CONFIG, "deprecationErrors": deprecated}

    def issue(cmd, reply):
        s = api.command(OPTIONS, db, cmd, reply)
        return replace(s, request={**s.request, "apiDeprecationErrors": deprecated})

    command, rows = metadata.reading(db)
    seed = issue({"insert": metadata.COLL, "documents": metadata.ROWS, "maxTimeMS": 60000,
                  "comment": {"profile": mode}}, ok(n=len(metadata.ROWS)))
    selected = issue({**command, "clientOperationKey": metadata.KEY, "$readPreference": {"mode": mode}}, rows)
    plan = History(label, (seed, selected, issue(command, rows)))
    return api.configured(plan, CLIENT, config) if driver else plan


def clock(profile):
    db = PREFIX + "clock_" + profile
    h = metadata.clocks(profile, db=db)
    steps = tuple(api_continuations.tagged(s, stable.STRICT, CLOCK) for s in h.steps)
    return History(db, steps, profile)


def retry(profile):
    db = PREFIX + "statement_" + profile
    cmd = {"findAndModify": child.COLL, "query": receipts.ROWS[0], "update": {"$inc": {"x": 1}},
           "upsert": True, "stmtId": 1, **receipts.SESSION}
    result = ok(value=None, lastErrorObject=Contains({"n": 1, "upserted": 1, "updatedExisting": False}))
    steps = [child.start()]
    for seen in ([], [1]):
        steps.append(api.command(RECEIPT, db, cmd, receipts.receipt(result, seen, single=True)))
    read = {"find": child.COLL}
    rows = [{"_id": 1, "x": 1}]
    steps.append(api.command(RECEIPT, db, read, placement.cursor(rows, db + "." + child.COLL)))
    steps.append(api.command(RECEIPT, "admin", {"endSessions": [{"id": child.SID}]}, ok()))
    return History(db, tuple(steps), profile)


def transaction(level):
    db = PREFIX + "concern_" + level
    steps = [child.start()]
    opts = {"lsid": {"id": child.SID}, "txnNumber": Long(1), "autocommit": False}
    steps.append(api.command(CONCERN, db, {"create": child.COLL, "writeConcern": {"w": "majority"}}, ok()))
    insert = {"insert": child.COLL, "documents": [child.DOC], **opts, "startTransaction": True,
              "readConcern": {"level": level}, "stmtId": 0}
    steps.append(api.command(CONCERN, db, insert, ok(n=1)))
    ns = db + "." + child.COLL
    read = {"find": child.COLL}
    steps.append(api.command(CONCERN, db, read, placement.cursor([], ns)))
    steps.append(api.command(CONCERN, db, {**read, **opts, "stmtId": 1}, placement.cursor([child.DOC], ns)))
    commit = {"commitTransaction": 1, **opts, "stmtId": 2, "writeConcern": {"w": "majority"}}
    steps.append(api.command(CONCERN, "admin", commit, ok()))
    steps.append(api.command(CONCERN, db, read, placement.cursor([child.DOC], ns)))
    steps.append(api.command(CONCERN, "admin", {"endSessions": [opts["lsid"]]}, ok()))
    return History(db, tuple(steps), profile="replica")


def histories(*, driver):
    for mode in PREFERENCES:
        for option in (True, False):
            yield application(mode, option, driver=driver)
    if not driver:
        for profile in ("replica", replica.ROUTER):
            yield clock(profile)
            yield retry(profile)
        for level in ("local", "majority", "snapshot"):
            yield transaction(level)


def independent(plan, index):
    if plan.name.startswith(PREFIX + "clock_"):
        return False
    return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
