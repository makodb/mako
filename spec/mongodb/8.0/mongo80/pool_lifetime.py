"""Rate-limited pool setup and shutdown with idle and in-use connections."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "pool-lifetime"
SIZE = 5
DB, COLLECTION = "pool_lifetime", "reads"
WAVES = {"single": 1, "default": None, "pair": 2, "triple": 3, "full": 5}
CLOSE = {"idle": 0, "one": 1, "two": 2}
TEARDOWN = {"socket_idle": 0, "socket_one": 1}


def history(mode):
    require(mode in WAVES or mode in CLOSE or mode in TEARDOWN, "one lifecycle trial")
    maximum = WAVES.get(mode, 2)
    held = CLOSE.get(mode, TEARDOWN.get(mode, 0))
    opts = {"maxPoolSize": SIZE, "retryReads": False}
    if maximum is not None:
        opts["maxConnecting"] = maximum
    req = {"options": opts, "held": held, "database": DB, "collection": COLLECTION, "profile": mode in TEARDOWN}
    expected = {"addresses": True, "allReady": True, "results": ["empty"] * SIZE,
                "opened": SIZE, "createdOnce": True, "released": SIZE,
                "peak": maximum or 2, "firstWave": maximum or 2}
    if mode not in WAVES:
        expected.update(closedOnce=True, idleBeforeClose=SIZE - held, heldAfterClose=held,
                        checkedInBeforeClose=True, reasons=True, rejected=True)
    if mode in TEARDOWN:
        expected.update(socketCount=SIZE, eventBeforeTeardown=True)
    step = Check("find", req, ("client.pool_lifetime_" + mode,), Contains(expected))
    return Program("pool_lifetime_" + mode, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(m) for m in (*WAVES, *CLOSE, *TEARDOWN)]
