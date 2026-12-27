"""Two independent predictions for session cleanup, plus callback deadlines."""

from . import server_faults, server_routers
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, Kind
from .timeout_prose import COLL, DB, OPTIONS

SUITE = "timeout-transactions"
END = "client.timeout_end_session"
IGNORE = "client.timeout_end_suppress"
ABORT = "client.timeout_callback_abort"
STARTED = "abortTransaction.started"
FAILED = "abortTransaction.failed"


def history(routed, mode, node=False):
    callback = mode == "callback"
    commands = ["insert", "abortTransaction"] if callback else ["abortTransaction"]
    data = {"failCommands": commands, "blockConnection": True, "blockTimeMS": 200}
    point = {"configureFailPoint": "failCommand", "data": data, "mode": {"times": len(commands)}}
    req = {"options": OPTIONS, "database": DB, "collection": COLL, "timeoutMS": 150,
           "install": point, "off": server_faults.OFF, "mode": mode,
           "document": {"_id": 1} if callback else {"x": 1}}
    if node:
        req["observer"] = "node"
    common = {"enabled": True, "disabled": True, "faults": len(commands)}
    if callback:
        expected = {**common, "result": "timeout", "elapsedUS": Kind.POSITIVE,
                    "events": ["insert.started", "insert.failed", STARTED, FAILED]}
        step = Check("insert", req, (ABORT,), expected)
    else:
        expected = Contains({**common, "result": "timeout", "elapsedUS": Distance(1, 150000)})
        independent = Contains({**common, "result": "success", "abortStarted": True})
        step = ComparedCall.alongside(Call((END,), "abortTransaction", req, expected), IGNORE, independent)
    prefix, profile = ("router", server_routers.PROFILE) if routed else ("replica", server_faults.PROFILE)
    if node:
        prefix = "node_" + prefix
    return Program("timeout_" + prefix + "_" + mode, (step,), profile, SUITE, 10 if callback else 9)


def histories():
    return ([history(router, mode) for router in (False, True) for mode in ("client", "operation", "callback")]
            + [history(router, mode, True) for router in (False, True)
               for mode in ("client", "session", "operation", "callback")])
