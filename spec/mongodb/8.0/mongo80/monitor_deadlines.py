"""Separate ordinary operation timeouts from the polling, streaming and RTT monitors."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require

SUITE = "monitor-deadlines"
APP = "monitor-deadline"
DB, COLLECTION = "monitor_limit", "data"
LIMIT, DELAY = 220, 460
MODES = {"poll": ("poll",), "stream": ("stream",), "roundtrip": ("rtt",), "both": ("stream", "rtt")}


def history(mode, timed):
    require(mode in MODES and type(timed) is bool, "timed or baseline monitor")
    protocol = "poll" if mode == "poll" else "stream"
    options = {"serverMonitoringMode": protocol, "heartbeatFrequencyMS": 500, "appname": APP,
               "retryReads": False, "directConnection": True, "connectTimeoutMS": 4000,
               "serverSelectionTimeoutMS": 5000}
    if timed:
        options["timeoutMS"] = LIMIT
    req = {"database": DB, "collection": COLLECTION, "delayMS": DELAY, "options": options,
           "delay": list(MODES[mode])}
    label = mode + ("_limited" if timed else "_unset")
    expected = {"read": "empty", "failed": 0, "monitorBudget": False, "separate": True, "invalid": False,
                "findLimit": Distance(1, LIMIT) if timed else None, "stable": True,
                "delays": [Distance(DELAY - 10, DELAY + 800) for _ in MODES[mode]], "continued": True}
    step = Check("find", req, ("client.monitor_deadline_" + label,), Contains(expected))
    return Program("monitor_deadline_" + label, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(k, timed) for k in MODES for timed in (False, True)]
