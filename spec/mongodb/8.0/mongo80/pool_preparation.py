"""The unified runner's bounded initialization phase precedes application commands."""

from . import fail_points, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "pool-preparation"
CASES = {"single": (1, 2, 6000), "routers": (2, 2, 6000), "timeout": (1, 1, 1800),
         "omitted": (1, 2, None), "zero": (1, 0, 6000)}


def history(mode):
    require(mode in CASES, "one preparation schedule")
    count, minimum, timeout = CASES[mode]
    entity = {"id": "app", "uriOptions": {"minPoolSize": minimum, "maxPoolSize": 3,
                                          "serverMonitoringMode": "poll"}}
    if timeout is not None:
        entity["awaitMinPoolSizeMS"] = timeout
    req = {"client": entity, "members": count, "holdCreation": mode == "timeout", "command": {"ping": 1}}
    wait = minimum > 0 and timeout is not None
    blocked = mode == "timeout"
    verdict = "timeout" if blocked else "ready" if wait else "skipped"
    expected = {"result": verdict, "pings": int(not blocked), "success": not blocked,
                "earlyPings": 0, "setupLeaks": 0, "held": blocked}
    if wait:
        expected.update(ready=[0 if blocked else minimum] * count, discovered=[True] * count,
                        ignored={"cmap": True, "sdam": True, "connections": True, "topology": True},
                        waitedUS=Distance(1795000, 3200000) if blocked else Distance(0, timeout * 1000))
    else:
        expected.update(waitedUS=0)
    if not blocked:
        expected["checkout"] = ["start", "out", "in"]
    name = "pool_preparation_" + mode
    return Program(name, (Check("ping", req, ("client." + name,), Contains(expected)),),
                   server_routers.PROFILE if count > 1 else fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(mode) for mode in CASES]
