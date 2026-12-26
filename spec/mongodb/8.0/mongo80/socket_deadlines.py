"""Socket deadlines before dispatch, after writing and over multiple reads."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require

SUITE = "socket-deadlines"
DB, COLLECTION = "socket_budgets", "values"
APP = "socket-budget-check"
LIMIT, STALL, GAP = 285, 460, 115
CASES = ("encoder", "written", "parts", "patient", "none", "plain")


def history(mode):
    require(mode in CASES, "one registered socket deadline")
    separate = mode in ("parts", "patient", "none")
    timed = mode != "none"
    options = {"directConnection": True, "appname": APP, "serverMonitoringMode": "poll",
               "serverSelectionTimeoutMS": 5000, "maxPoolSize": 1, "retryReads": False}
    if timed:
        options["timeoutMS"] = 1400 if mode == "patient" else LIMIT
    req = {"options": options, "mode": mode, "database": DB, "collection": COLLECTION,
           "sleepMS": STALL if mode in ("encoder", "written") else 0,
           "fragments": [4, 12, 8] if separate else [],
           "delays": [620 if mode == "none" else GAP, GAP, GAP, GAP] if separate else []}
    expires = mode in ("encoder", "written", "parts")
    sent = mode != "encoder"
    expected = {"result": "timeout" if expires else "empty", "checkout": True, "returned": True,
                "recovered": True, "serverReads": int(sent), "writes": int(sent),
                "closed": expires and sent, "sameConnection": not (expires and sent),
                "writeBudget": True, "fresh": True, "invalid": False}
    if mode in ("encoder", "written"):
        expected.update(pausedMS=Distance(STALL - 10, STALL + 700), reads=0)
    elif separate:
        total = sum(req["delays"])
        expected.update(elapsedMS=Distance(LIMIT - 55, 395) if expires else Distance(total - 25, total + 800),
                        readReturns=Distance(2, 3) if expires else Distance(4, 4096))
    if mode in ("parts", "plain", "patient"):
        expected.update(readBudget=True)
    step = Check("find", req, ("client.socket_clock_" + mode,), Contains(expected))
    return Program("socket_clock_" + mode, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(k) for k in CASES]
