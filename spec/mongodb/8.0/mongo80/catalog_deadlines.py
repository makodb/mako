"""Non-tailable catalog cursors after a caller pause longer than timeoutMS."""

from . import fail_points, server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "catalog-deadlines"
DB = "deadline_catalog"
COLL = "items"
LIMIT = 200
MODES = ("default", "lifetime", "iteration", "buffered", "missing", "close", "override", "implicit", "bound")
KINDS = {"listIndexes": "index", "listCollections": "collection"}


def names(command):
    return ["_id_", "k_1", "j_1", "m_1"] if command == "listIndexes" else [COLL, "a", "b", "c"]


def history(command, mode):
    require(command in KINDS and mode in MODES, "registered catalog deadline")
    options = {"batchSize": 2 if mode == "buffered" else 1}
    if mode != "missing":
        options["timeoutMS"] = LIMIT
    if mode != "default":
        options["timeoutMode"] = "iteration" if mode in ("missing", "iteration") else "cursorLifetime"
    req = {"observer": "node", "catalogDeadline": True, "database": DB, "collection": COLL,
           "command": command, "mode": mode, "options": options, "names": names(command), "pauseMS": LIMIT + 80}
    iteration = mode == "iteration"
    close = mode in ("close", "override", "implicit", "bound")
    if mode == "missing":
        result = {"result": "invalid", "commands": []}
    else:
        result = {"result": "ok" if iteration or close else "timeout",
                  "commands": [command, "getMore"] if iteration else [command],
                  "maxTimeMS": [None, None] if iteration else [Distance(1, LIMIT)],
                  "live": True, "pauseUS": Distance(LIMIT * 1000, 30_000_000),
                  "valid": True, "count": 2 if iteration or mode == "buffered" else 1}
        if close:
            result.update(kills=1, killed=True, killFailures=0)
        if mode in ("override", "bound"):
            req.update(install=server_retries.fail("killCursors", blockConnection=True, blockTimeMS=600),
                       off=server_faults.OFF)
            if mode == "override":
                req.update(closeMS=1500)
                result.update(faults=1, closeUS=Distance(550000, 1500000))
            else:
                # A cursor close can suppress its own error. Observe the failed
                # command and elapsed budget independently of the public return.
                del result["result"]
                result.update(faults=1, killed=False, killFailures=1, closeUS=Distance(100000, 500000))
    tag = KINDS[command] + "_" + mode
    step = Check(command, req, ("client.deadline_" + tag,), Contains(result))
    return Program("catalog_deadline_" + tag, (step,), fail_points.PROFILE, SUITE, MODES.index(mode))


def histories():
    return [history(c, mode) for c in KINDS for mode in MODES]
