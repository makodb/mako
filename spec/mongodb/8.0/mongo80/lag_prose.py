"""Driver-facing max staleness prose programs, separate from wire validation."""

from . import fail_points, server_faults, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, Kind, Number

SUITE = "max-staleness"
PREFIX = "helper_lag_"
DB = "lag_probe"
COLL = "items"


def histories():
    period = "heartbeatFrequencyMS=500"
    settings = {"serverSelectionTimeoutMS": 10000, "socketTimeoutMS": 10000}
    req = {"query": period, "options": settings, "waitMS": 5000}
    expected = {"ok": True, "intervalsUS": [Distance(250000, 1000000)] * 2}
    check = Check("ping", req, ("client.lag_cadence",), expected)
    yield Program(PREFIX + "interval", (check,), fail_points.PROFILE, SUITE, 0)

    req = {"query": period, "options": settings, "database": DB, "collection": COLL,
           "writes": [{"_id": 1}, {"_id": 2}], "waitMS": 1000}
    expected = {"inserted": [1, 2], "datesMS": [Kind.POSITIVE, Kind.POSITIVE], "advanceMS": Distance(1, 9999)}
    check = Check("insert", req, ("client.lag_last_write",), expected)
    yield Program(PREFIX + "last_write", (check,), server_faults.PROFILE, SUITE, 1)

    for i, seconds in enumerate((120, None, -1), 2):
        query = "readPreference=secondary"
        mode = {"mode": "secondary"}
        if seconds is not None:
            query += "&maxStalenessSeconds=" + str(seconds)
        if seconds == 120:
            mode["maxStalenessSeconds"] = Number(seconds, True)
        req = {"query": query, "options": settings, "database": DB, "collection": COLL}
        result = {"row": None, "starts": [{"databaseName": DB, "router": 1,
                  "command": Contains({"find": COLL, "filter": {}, "$readPreference": mode})}]}
        check = Check("find", req, ("client.lag_forward" if seconds == 120 else "client.lag_omit",), result)
        yield Program(PREFIX + ("default" if seconds is None else str(seconds)),
                      (check,), server_routers.PROFILE, SUITE, i)
