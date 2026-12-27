"""Timeouts while reading, flushing or aborting a public GridFS stream."""

from . import fail_points, server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Kind
from .timeout_prose import DB, OPTIONS


SUITE = "timeout-gridfs"
PROFILES = (fail_points.PROFILE, server_faults.PROFILE, server_routers.PROFILE)
ACTIONS = {"close": "insert", "abort": "delete", "read": "find"}
FILE = {"_id": {"$oid": "000000000000000000000005"}, "length": 10, "chunkSize": 4,
        "uploadDate": {"$date": "1970-01-01T00:00:00.000Z"}, "md5": "57d83cd477bfb1ccd975ab33d827a92b",
        "filename": "length-10", "contentType": "application/octet-stream", "aliases": [], "metadata": {}}


def history(profile, action):
    command = ACTIONS[action]
    program = {"action": action, "database": DB, "options": OPTIONS, "timeoutMS": 150,
               "collections": ["fs.files", "fs.chunks"], "off": server_faults.OFF,
               "install": server_retries.fail(command, blockConnection=True, blockTimeMS=200)}
    expected = {"enabled": True, "disabled": True, "faults": 1, "opened": True,
                "timeout": True, "elapsedUS": Kind.POSITIVE}
    if action == "read":
        program["file"] = FILE
        expected["finds"] = [DB + ".fs.files", DB + ".fs.chunks"]
    else:
        program["filename"] = "filename"
        program["bytes"] = [18] if action == "close" else [1, 2, 3, 4]
        if action == "abort":
            program["chunkSizeBytes"] = 2
    step = Check(command, program, ("client.timeout_grid_" + action,), expected)
    name = "grid_timeout_" + profile.replace("-", "_") + "_" + action
    return Program(name, (step,), profile, SUITE, 7 if action == "read" else 6)


def expiration(action):
    """Idle for longer than the lifetime, then require no new blocking file work."""
    setup = history(PROFILES[0], action)
    step, = setup.steps
    request = {k: v for k, v in step.request.items() if k not in ("install", "off", "file")}
    request["idleMS"] = 225
    if action == "read":
        request.update(contents=[1, 2, 3, 4], filename="readable", chunkSizeBytes=2)
    expected = {"result": "timeout", "commands": [], "elapsedUS": Kind.POSITIVE,
                "idleUS": Kind.POSITIVE, "expired": True, "control": True}
    check = Check(step.command, request, ("client.timeout_grid_lifetime",), expected)
    return Program("grid_lifetime_" + action, (check,), setup.profile, SUITE, 8)


def histories():
    return ([history(profile, action) for profile in PROFILES for action in ACTIONS]
            + [expiration(action) for action in ACTIONS])
