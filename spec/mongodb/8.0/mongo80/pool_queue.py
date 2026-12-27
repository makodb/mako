"""Measure connection checkout and ordered waiters on an occupied one-connection pool."""

from . import fail_points
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "pool-queue"
DB, COLLECTION = "queue_budgets", "calls"
SUCCESS = ["start", "out", "find", "reply", "in"]
EXPIRED = ["start", "timeout"]
# waitQueueTimeoutMS, per-operation timeout in ms, already spent, expected timeout
SINGLE = {"legacy": (180, None, 0, True), "long": (180, 2100, 0, False),
          "short": (2200, 190, 0, True), "spent": (2200, 600, 370, True),
          "zero": (180, None, 0, False), "patient": (2200, None, 0, False)}
GROUPS = {"fifo": [None] * 5, "middle": [None, None, 180, None, None],
          "edges": [160, None, None, None, 180]}


def history(mode):
    require(mode in SINGLE or mode in GROUPS, "one reviewed queue schedule")
    if mode in SINGLE:
        queue, limit, spent, expired = SINGLE[mode]
        limits, misses = [limit], [1] if expired else []
    else:
        limits = list(GROUPS[mode])
        queue, spent = 3100, 0
        misses = [n for n, limit in enumerate(limits, 1) if limit is not None]
    req = {"options": {"waitQueueTimeoutMS": queue, "maxPoolSize": 1, "retryReads": False},
           "holdMS": 530, "spentMS": spent, "limits": limits, "database": DB, "collection": COLLECTION}
    if mode == "zero":
        req["options"]["timeoutMS"] = 0
    arrivals = list(range(len(limits) + 1))
    service = [i for i in arrivals if i not in misses]
    expected = {"arrivals": arrivals, "service": service, "returns": service,
                "traces": [EXPIRED if i in misses else SUCCESS for i in arrivals],
                "outcomes": ["timeout" if i in misses else "ok" for i in arrivals],
                "oneConnection": True, "addresses": True, "orderedLaunch": True,
                "heldUS": Distance(500000, 1300000)}
    if mode in SINGLE:
        expected["waitUS"] = [Distance(105000, 400000) if expired else Distance(470000, 1500000)]
        if mode == "long":
            expected["budgets"] = [None, Distance(700, 1630)]
    else:
        expected["expiredWhileHeld"] = True
    step = Check("find", req, ("client.pool_queue_" + mode,), Contains(expected))
    if mode == "zero":
        legacy = history("legacy").steps[0]
        step = ComparedCall.alongside(Call(step.rules, "find", req, step.expect),
                                      "client.pool_queue_default", legacy.expect)
    return Program("pool_queue_" + mode, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(m) for m in (*SINGLE, *GROUPS)]
