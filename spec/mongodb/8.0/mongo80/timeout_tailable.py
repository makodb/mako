"""Blocking tailable cursors with the published and capped collection setups."""

from . import fail_points, server_faults, server_retries, server_routers
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains
from .timeout_prose import COLL, DB, OPTIONS

SUITE = "timeout-tailable"
BLOCK = "client.timeout_tail_block"
ORDINARY = "client.timeout_tail_ordinary"
OPTIONS_RULE = "client.timeout_tail_options"
PROFILES = (fail_points.PROFILE, server_faults.PROFILE, server_routers.PROFILE)
VALIDATION = {"lifetime": {"timeoutMode": "cursorLifetime"},
              "equal": {"awaitData": True, "maxAwaitTimeMS": 20},
              "greater": {"awaitData": True, "maxAwaitTimeMS": 21}}


def history(profile, mode):
    req = {"observer": "node", "database": DB, "collection": COLL, "options": OPTIONS,
           "timeoutMS": 20, "mode": mode, "cursor": {"tailable": True, **VALIDATION.get(mode, {})}}
    if mode in VALIDATION:
        step = Check("find", req, (OPTIONS_RULE,), Contains({"result": "invalid"}))
    else:
        control = server_retries.fail("getMore", blockConnection=True, blockTimeMS=15)
        control["mode"] = "alwaysOn"
        req.update(install=control, off=server_faults.OFF, document={"x": 1})
        expected = Contains({"nonzero": True, "first": True, "beforeMore": True,
                             "result": "timeout", "commands": ["find", "getMore", "getMore"],
                             "maxTimeMS": [False, False, False], "faults": 2})
        if mode == "ordinary":
            separate = Contains({"result": "serverError", "nonzero": False, "first": False,
                                 "commands": ["find"], "faults": 0})
            step = ComparedCall.alongside(Call((BLOCK,), "find", req, expected), ORDINARY, separate)
        else:
            req.update(create={"capped": True, "size": 1048576})
            step = Check("find", req, (BLOCK,), expected)
    return Program("tail_deadline_" + profile.replace("-", "_") + "_" + mode, (step,), profile, SUITE, 5)


def histories():
    return ([history(profile, mode) for profile in PROFILES for mode in ("ordinary", "capped")]
            + [history(PROFILES[0], mode) for mode in VALIDATION])
