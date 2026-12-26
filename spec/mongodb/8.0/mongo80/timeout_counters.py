"""Charge each read timeout to the limit that supplied the effective budget."""

from . import read_limits, replica
from .client import ClientHistory
from .commit_counts import counter
from .terms import Contains, fail, ok, require


DEFAULT = "killedDueToDefaultMaxTimeMSExpired"
EXPLICIT = "killedDueToMaxTimeMSExpired"
NAMES = ("find", "count", "distinct", "aggregate")


def metrics(default, explicit, *, first=False):
    counts = {name: counter(name, first, n) for name, n in ((DEFAULT, default), (EXPLICIT, explicit))}
    return ok(metrics=Contains({"operation": Contains(counts)}))


def program(name):
    require(name in NAMES, "measured read")
    app, send = read_limits.principals("read")
    steps = read_limits.workload(name).steps
    for step in steps[:7]:
        send("setup", 0, step.request, step.expect)
    base, result = steps[7].request, steps[2].expect
    status = {"serverStatus": 1, "$db": "admin"}
    require(read_limits.effective(base, 1) == 1 and "maxTimeMS" not in base, "cluster budget")
    default, explicit = 0, 0
    send("counters", 0, status, metrics(default, explicit, first=True))
    # Each probe differs from the measured read by only its time selection.
    # Both explicit positive limits are shorter than the 5 ms profile control.
    for limit in (None, 0, 1, 2, 50000, None):
        request = base if limit is None else {**base, "maxTimeMS": limit}
        if limit in (0, 50000):
            send("explicit" if not limit else "longer", 1, request, result)
        else:
            send("reader" if limit is None else "short", 1, request, fail(50), success=False)
            default += int(limit is None)
            explicit += int(limit is not None)
        send("counters", 0, status, metrics(default, explicit))
    reset = steps[9]
    send("setup", 0, reset.request, reset.expect)
    send("reset", 1, base, result)
    send("counters", 0, status, metrics(default, explicit))
    return ClientHistory("driver-read-limit-counts-" + name, tuple(app.calls), replica.SECURE)


def histories():
    return [program(name) for name in NAMES]
