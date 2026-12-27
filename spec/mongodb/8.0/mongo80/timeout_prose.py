"""Published client-side operations timeout programs on private deployments."""

from . import fail_points, server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Bind, Distance, Kind, Metric, Ref, ok


BATCHES = "timeout-batches"
INSERT = "client.timeout_insert_batches"
BULK = "client.timeout_bulk_batches"
OPTIONS = {"readConcernLevel": "majority", "w": "majority", "readPreference": "primary"}
DB = "db"
COLL = "coll"
BSON = 16 * 1024 * 1024
MESSAGE = 48000000


def limits(command):
    return {"install": server_retries.fail(command, 2, blockConnection=True, blockTimeMS=1010),
            "off": server_faults.OFF}


def batches(bulk):
    command = "bulkWrite" if bulk else "insert"
    name = "admin" if bulk else DB
    size = BSON - 500 if bulk else 1024 * 1024
    count = MESSAGE // BSON + 1 if bulk else 50
    req = {"database": DB, "collection": COLL, "command": command,
           "options": OPTIONS, "timeoutMS": 2000, "size": size, "count": count, **limits(command)}
    before = Bind("entries", Kind.NONNEGATIVE)
    expected = {"install": ok(count=before), "off": ok(count=Metric(Ref(before.name, before.kind), 2)),
                "limits": [BSON, MESSAGE], "timeout": True, "models": count, "decreasing": True,
                "events": [{"command": command, "database": name, "namespace": DB + "." + COLL,
                            "maxTimeMS": Distance(1, upper)} for upper in (2000, 991)]}
    if bulk:
        expected["bulkError"] = {"outerTimeoutFlag": Kind.BOOLEAN, "nestedTimeoutInMessage": True,
                                 "inserted": 2, "writeErrors": 0, "concernErrors": 0}
    step = Check(command, req, (BULK if bulk else INSERT,), expected)
    return Program("helper_timeout_" + command, (step,), fail_points.PROFILE, BATCHES, 11 if bulk else 1)


SELECTION = "timeout-selection"
NO_SERVER = "client.timeout_no_server"


def selection():
    programs = []
    for i, (operation, selection_ms) in enumerate(((None, 10), (10, 20), (20, 10), (0, 10)), 1):
        option = "" if operation is None else f"timeoutMS={operation}&"
        uri = f"mongodb://invalid/?{option}serverSelectionTimeoutMS={selection_ms}"
        req = {"invalidURI": uri, "options": OPTIONS, "command": {"ping": 1}}
        expected = {"localNameError": True, "pingStarts": 0, "serverSelectionTimeout": True,
                    "elapsedUS": Distance(1, 15000), "controlPing": True}
        step = Check("ping", req, (NO_SERVER,), expected)
        programs.append(Program("helper_timeout_unresolved_" + str(i), (step,), "standalone", SELECTION, i))
    return programs


def histories():
    return [batches(False), batches(True), *selection()]
