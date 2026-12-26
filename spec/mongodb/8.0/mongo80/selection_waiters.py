"""Match applicant sets waiting for topology changes and for a single checkout."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import require


SUITE = "selection-waiters"
SIZES = (1, 4, 12)
PHASES = ("selection", "checkout")
DB, COLLECTION = "waiting", "empty"
FIND = ["selected", "start", "out", "find", "reply", "in"]


def history(n):
    require(type(n) is int and n in SIZES, "one reviewed thread count")
    req = {"workers": n, "holdMS": 50, "database": DB, "collection": COLLECTION,
           "options": {"maxPoolSize": 1, "retryReads": False, "serverSelectionTimeoutMS": 8000,
                       "waitQueueTimeoutMS": 8000, "serverMonitoringMode": "poll"}}
    expected = {}
    for phase in PHASES:
        waiting = ["waiting"] if phase == "selection" else FIND[:2]
        trace = waiting + FIND if phase == "selection" else FIND
        expected[phase] = {"blocked": [waiting] * n, "traces": [trace] * n, "outcomes": ["ok"] * n,
                           "stillHeld": True, "oneSocket": True, "correctRequests": True}
    name = f"selection_waiters_{n}"
    return Program(name, (Check("find", req, ("client." + name,), expected),), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(n) for n in SIZES]
