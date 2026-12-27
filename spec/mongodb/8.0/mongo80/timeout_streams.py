"""Deadlines for blocking change stream iteration and resume attempts."""

from . import server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Kind
from .timeout_prose import COLL, DB, OPTIONS

SUITE = "timeout-streams"
BLOCK = "client.timeout_stream_block"
AWAIT = "client.timeout_stream_await"
RESUME = "client.timeout_stream_resume"
PROFILES = (server_faults.PROFILE, server_routers.PROFILE)
ACTIONS = ("block", "equal", "greater", "resume")


def history(profile, action):
    req = {"database": DB, "collection": COLL, "options": OPTIONS, "action": action,
           "timeoutMS": 150 if action == "resume" else 20}
    if action in ("equal", "greater"):
        req["maxAwaitTimeMS"] = req["timeoutMS"] + int(action == "greater")
        rule = AWAIT
        expected = Contains({"invalid": True})
    else:
        resume = action == "resume"
        point = server_retries.fail("getMore", blockConnection=True, blockTimeMS=200 if resume else 15)
        if not resume:
            point["mode"] = "alwaysOn"
        req.update(install=point, off=server_faults.OFF)
        expected = {"opened": True, "nonzero": True, "timeout": True, "elapsedUS": Kind.POSITIVE,
                    "commands": ["aggregate", "getMore"] + ([] if resume else ["getMore"]),
                    "faults": 1 if resume else 2}
        rule = RESUME if resume else BLOCK
        if resume:
            req["second"] = server_retries.fail("aggregate", errorCode=2)
            expected.update(alive=True, resumed=["aggregate"], code=2, resumeFaults=1)
    step = Check("aggregate", req, (rule,), expected)
    name = "stream_deadline_" + profile.replace("-", "_") + "_" + action
    return Program(name, (step,), profile, SUITE, ACTIONS.index(action))


def histories():
    return [history(profile, action) for profile in PROFILES for action in ACTIONS]
