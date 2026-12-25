"""Strict explain verbosity and cursor disposal with live and retired handles."""

from . import api_cursor_fields as cursor, api_strict_fields as api, explain, placement
from .terms import Bind, Contains, History, Kind, Number, Ref, ok, require


SUITE = "stable-cursor-options"
PREFIX = "api_stable_cursor_"
COLL, ROWS = cursor.COLL, cursor.ROWS
PLAN = "api.stable_explain"
KILL = "api.stable_kill"
CLIENT = "client.stable_cursor"
FIND = {"find": COLL, "sort": {"_id": 1}}


def database(label, driver):
    return ("c_" if driver else "w_") + PREFIX + label.lower()


def seed(rule, db):
    return api.command(rule, db, {"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))


def finish(label, rule, db, steps, driver):
    read = api.command(rule, db, FIND, placement.cursor(ROWS, db + "." + COLL))
    plan = History(PREFIX + label, (*steps, read))
    return api.monitored(plan, CLIENT) if driver else plan


def describe(mode, *, driver):
    require(mode in explain.MODES, "versioned explain verbosity")
    label = "plan_" + (mode or "default")
    db = database(label, driver)
    steps = [seed(PLAN, db)]
    for minimum, count in ((2, 2), (4, 0)):
        inner = {"find": COLL, "filter": {"_id": {"$gte": minimum}}}
        cmd = {"explain": inner, "comment": {"lower": minimum}}
        if mode:
            cmd["verbosity"] = mode
        result = explain.reply(db + "." + COLL, mode, Number(count, True))
        steps.append(api.command(PLAN, db, cmd, result))
        rows = [row for row in ROWS if row["_id"] >= minimum]
        ordered = {**inner, "sort": FIND["sort"]}
        steps.append(api.command(PLAN, db, ordered, placement.cursor(rows, db + "." + COLL)))
    return finish(label, PLAN, db, steps, driver)


def close(mixed, *, driver):
    label = "mixed" if mixed else "one"
    db = database(label, driver)
    steps = [seed(KILL, db)]

    def issue(body, reply):
        steps.append(api.command(KILL, db, body, reply))

    def open_cursor(name):
        first = Contains({"id": Bind(name, Kind.LIVE_CURSOR), "ns": db + "." + COLL, "firstBatch": ROWS[:1]})
        issue({**FIND, "batchSize": 1}, ok(cursor=first))
        return Ref(name, Kind.LIVE_CURSOR)

    def dispose(ids, killed, missing):
        command = {"killCursors": COLL, "cursors": ids}
        issue(command, ok(cursorsKilled=killed, cursorsNotFound=missing, cursorsAlive=[], cursorsUnknown=[]))

    a = open_cursor("first")
    b = open_cursor("second") if mixed else None
    dispose([], [], [])
    dispose([a], [a], [])
    if mixed:
        dispose([a, b], [b], [a])
    for handle in ([a, b] if mixed else [a]):
        dispose([handle], [], [handle])
        issue({"getMore": handle, "collection": COLL}, cursor.gone())
    return finish(label, KILL, db, steps, driver)


def histories(*, driver):
    for mode in explain.MODES:
        yield describe(mode, driver=driver)
    for mixed in (False, True):
        yield close(mixed, driver=driver)


def independent(plan, index):
    # A failed open cannot bind its handle. Later disposal and read
    # commands depend only on the handles established before disposal.
    offset = int(plan.name.startswith("driver-"))
    first = 2 if "plan_" in plan.name else 4 if plan.name.endswith("_mixed") else 3
    return offset + first <= index < len(plan.steps)
