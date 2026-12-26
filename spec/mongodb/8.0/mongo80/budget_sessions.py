"""Session defaults and callback lifetimes measured on a replica set."""

from . import server_faults
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require

SUITE = "session-deadlines"
DB, COLLECTION = "session_budgets", "checks"
LEVELS = {"client": 7600, "session": 5500, "operation": 3400}
MODES = ("commit", "abort", "end", "callback", "update")
PAUSE = 400
OUTSIDE = 1350
DIRECT = 2050


def history(mode, level, conflict=None):
    require(mode in MODES and level in LEVELS, "registered session deadline")
    callback = mode in ("callback", "update")
    require(conflict is None or (mode == "callback" and type(conflict) is int and conflict in (0, 1700)),
            "explicit override in a timed callback")
    req = {"observer": "node", "sessionBudget": True, "mode": mode, "database": DB, "collection": COLLECTION,
           "client": {"timeoutMS": LEVELS["client"]}, "session": {}, "operation": {}, "insertMS": DIRECT}
    if level != "client":
        req["session"]["defaultTimeoutMS"] = LEVELS["session"]
    if level == "operation":
        req["operation"]["timeoutMS"] = LEVELS[level]
    initial = LEVELS[level]
    limit = Distance(initial - 900, initial)
    terminal = "commitTransaction" if (mode == "commit" or callback) and conflict is None else "abortTransaction"
    events = ["insert"]
    limits = [limit if callback else Distance(DIRECT - 900, DIRECT)]
    name = mode + "_" + level
    if callback:
        req.update(pauseMS=PAUSE, outsideMS=OUTSIDE)
        events.append("outside")
        limits.append(Distance(OUTSIDE - 900, OUTSIDE))
        if conflict is None:
            events.append("update" if mode == "update" else "find")
            limit = Distance(initial - PAUSE - 900, initial - PAUSE + 40)
            limits.append(limit)
        else:
            req["overrideMS"] = conflict
            name += "_zero" if conflict == 0 else "_finite"
    events.append(terminal)
    limits.append(limit)
    expected = {"events": events, "maxTimeMS": limits, "session": True, "transaction": True, "ended": True,
                "result": "ok" if conflict is None else "validation", "visible": terminal == "commitTransaction",
                "callbacks": int(callback), "inserted": True}
    if callback:
        expected.update(isolated=True, pausedUS=Distance((PAUSE - 20) * 1000, (PAUSE + 600) * 1000))
        if conflict is None:
            expected.update(confirmed=True, consumedMS=Distance(PAUSE - 40, PAUSE + 900))
        else:
            expected.update(differenceMS=Distance(0, 250))
    key = "client.session_budget_" + name
    step = Check("insert", req, (key,), Contains(expected))
    return Program("session_deadline_" + name, (step,), server_faults.PROFILE, SUITE, 0)


def histories():
    return ([history(mode, level) for mode in MODES for level in LEVELS] +
            [history("callback", level, v) for level in LEVELS for v in (0, 1700)])
