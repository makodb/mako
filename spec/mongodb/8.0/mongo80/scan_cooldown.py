"""Network cooldown is per server for the single-threaded libmongoc client."""

from . import fail_points, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "scan-cooldown"
MODES = ("rescan", "auto", "option", "pair")
SCHEDULE = (0, 900, 4200, 5350)


def history(mode):
    require(mode in MODES, "one scanner schedule")
    pair, continuous = mode == "pair", mode == "auto"
    times = [0] if continuous else list(SCHEDULE)
    options = {"directConnection": not pair, "serverSelectionTryOnce": not continuous,
               "serverSelectionTimeoutMS": 8000, "connectTimeoutMS": 2000, "heartbeatFrequencyMS": 500}
    if mode == "option":
        options["cooldownMS"] = 1
    req = {"api": "mongoc_client_command_simple", "command": {"ping": 1},
           "database": "admin", "options": options, "atMS": times}
    outcome = [True] * len(times) if pair or continuous else [False, False, False, True]
    scans = [2] if continuous else [1, 1, 1, 2]
    expected = {"replies": outcome, "monitored": [int(ok) for ok in outcome],
                "pings": [int(ok) for ok in outcome], "greetings": scans,
                "reconnectUS": Distance(5000000, 6400000),
                "atUS": [0] + [Distance(t * 1000, t * 1000 + 450000) for t in times[1:]],
                "otherGreetings": [1, 2, 3, 4] if pair else [0] * len(times)}
    if pair:
        expected["peers"] = [1, 1, 1, Distance(0, 1)]
    else:
        expected["peers"] = [0 if ok else None for ok in outcome]
    name = "scan_cooldown_" + mode
    step = Check("ping", req, ("client." + name,), Contains(expected))
    return Program(name, (step,), server_routers.PROFILE if pair else fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(mode) for mode in MODES]
