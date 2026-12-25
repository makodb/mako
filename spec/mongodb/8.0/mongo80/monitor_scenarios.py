"""Public SDAM monitor scenarios on isolated local endpoints."""

from . import fail_points, server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Advanced, Bind, Distance, Elements, Kind, OneOf, Ref, ok, same_pattern

SUITE = "sdam-monitors"
SLEEP = "client.monitor_sleep"
READY = "client.monitor_pool_recovery"
UNAVAILABLE = "client.monitor_no_seeds"
RULES = {SLEEP, READY, UNAVAILABLE}


def unavailable():
    req = {"seeds": 2, "command": {"ping": 1}, "options": {"serverSelectionTimeoutMS": 1200}}
    expected = {"constructed": True, "failedSeeds": 2, "selectionTimeout": True, "control": True}
    step = Check("ping", req, (UNAVAILABLE,), expected)
    return Program("monitor_unavailable", (step,), "standalone", SUITE, 0)


def program(recovery):
    name = "SDAMPoolManagementTest" if recovery else "SDAMMinHeartbeatFrequencyTest"
    times = 2 if recovery else 5
    options = {"directConnection": True, "appname": name, "serverSelectionTimeoutMS": 5000}
    if recovery:
        options["heartbeatFrequencyMS"] = 500
    install = server_retries.fail("hello", times, errorCode=1234, appName=name)
    install["data"]["failCommands"].append("isMaster")
    request = {"options": options, "install": install, "off": server_faults.OFF, "command": {"ping": 1}}
    count = Bind("failedChecks", Kind.NONNEGATIVE)
    expected = {"install": ok(count=count), "off": ok(count=Advanced(Ref(count.name, count.kind), times)),
                "entries": times, "ping": True}
    if recovery:
        callbacks = Elements(OneOf(("succeeded", "failed", "ready", "cleared")), 6)
        expected.update(callbacks=callbacks, firstReady=True, failedAndCleared=True, recoveredAndReady=True)
    else:
        expected.update(elapsedUS=Distance(2000000, 3500000))
    step = Check("ping", request, (READY if recovery else SLEEP,), expected)
    return Program("monitor_recovery" if recovery else "monitor_minimum", (step,), fail_points.PROFILE,
                   SUITE, 2 if recovery else 1)


def histories():
    return [unavailable(), program(False), program(True)]


def registered(plan):
    return type(plan) is Program and any(same_pattern(plan, p) for p in histories())

def order(events):
    """Project the three checkpoints in the pool management scenario."""
    try:
        ready = events.index("ready")
        initial = events.index("succeeded") < ready
        failed = events.index("failed", ready + 1)
        cleared = events.index("cleared", ready + 1)
        changed = max(failed, cleared)
        recovered = events.index("succeeded", changed + 1)
        after = events.index("ready", ready + 1)
    except ValueError:
        return {"firstReady": False, "failedAndCleared": False, "recoveredAndReady": False}
    return {"firstReady": initial, "failedAndCleared": changed < after, "recoveredAndReady": recovered < after}
