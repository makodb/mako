"""End a logical session three times and test two replacements while both are live."""

from . import server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "end-session"
DB, COLLECTION = "logical_end", "items"
STATES = ("unused", "read", "starting", "active", "commit", "abort", "abort_error")
WRITERS = ("active", "commit", "abort", "abort_error")


def history(observer, state):
    require(observer in ("python", "node") and state in STATES, "registered endSession path")
    req = {"observer": observer, "logicalEnd": True, "state": state, "database": DB, "collection": COLLECTION}
    events = ["before.find"] if state == "read" else []
    if state in WRITERS:
        events.append("before.insert")
        events.append({"commit": "before.commitTransaction", "abort": "before.abortTransaction"}.get(
            state, "first.abortTransaction"))
    if state == "abort_error":
        req.update(install=server_retries.fail("abortTransaction", errorCode=2), off=server_faults.OFF)
    expect = {"owner": True, "before": True, "ended": [True] * 3,
              "read": "ended", "write": "ended", "distinct": True, "identity": True,
              "visible": state == "commit", "outside": True,
              "events": events + ["a.find", "b.find", "again.find"],
              "errors": [2] if state == "abort_error" else []}
    if state == "abort_error":
        expect["faults"] = 1
    label = observer + "_" + state
    step = Check("find", req, ("client.logical_end_" + label,), Contains(expect))
    return Program("logical_end_" + label, (step,), server_faults.PROFILE, SUITE, 0)


def histories():
    return [history(name, s) for name in ("python", "node") for s in STATES]
