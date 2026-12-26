"""Stateful validator decisions on real SRV monitor threads."""

from . import server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, Kind, require


SUITE = "srv-rescans"
OWNER = "test1.test.build.10gen.cc"
TARGET = "localhost.test.build.10gen.cc"
INITIAL = [27017, 27018]
EXPANDED = [*INITIAL, 27019]
MODES = ("allow", "deny", "exception", "string", "integer", "null")
INTERVAL = 60000
HEARTBEAT = 1000


def history(mode):
    require(mode in MODES, "published rescan or non-boolean control")
    retry = mode != "allow"
    req = {"mode": mode, "owner": OWNER, "target": TARGET, "initial": INITIAL, "expanded": EXPANDED,
           "intervalMS": INTERVAL, "waitMS": 2 * INTERVAL, "heartbeatMS": HEARTBEAT}
    expected = {"initial": INITIAL, "initialCallbacks": [TARGET, TARGET],
                "during": INITIAL if retry else EXPANDED, "final": EXPANDED,
                "pings": [True] * 3, "local": True, "names": True, "onWorker": True, "complete": True,
                "initialMS": Distance(INTERVAL, 2 * INTERVAL), "rescans": Kind.POSITIVE,
                "connectedDuring": not retry, "newHeartbeat": True,
                "recoveryMS": Distance(0, 2 * HEARTBEAT) if retry else None}
    step = Check("ping", req, ("client.srv_rescan_" + mode,), Contains(expected))
    return Program("srv_rescan_" + mode, (step,), server_routers.PROFILE, SUITE, 0)


def histories():
    return [history(mode) for mode in MODES]
