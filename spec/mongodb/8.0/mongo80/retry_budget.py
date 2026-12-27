"""Distinguish retry exhaustion, a permanent error and eventual success under one budget."""

from . import server_faults, server_retries
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require

SUITE = "retry-deadlines"
DB, COLLECTION = "retry_budgets", "attempts"
LIMIT, DELAY = 500, 110
MODES = ("timeout", "baseline", "success", "zero", "disabled", "permanent")
COUNT = 3


def history(command, mode):
    write = command == "insert"
    require(command in ("find", "insert") and (mode in MODES or mode == "duplicate" and write),
            "read or write with a fixed error sequence")
    options = {"retryWrites" if write else "retryReads": mode != "disabled"}
    if mode != "baseline":
        options["timeoutMS"] = {"timeout": LIMIT, "zero": 0}.get(mode, 3000)
    permanent = mode == "permanent"
    transient = 6
    code = 2 if permanent else transient
    count = COUNT if mode != "timeout" else 9
    data = {"blockConnection": True, "blockTimeMS": DELAY, "errorCode": code}
    if write:
        data["errorLabels"] = [] if permanent else ["RetryableWriteError"]
    req = {"command": command, "database": DB, "collection": COLLECTION, "options": options,
           "duplicate": mode == "duplicate", "install": server_retries.fail(command, count, **data),
           "off": server_faults.OFF}
    expected = {"budgetValid": True, "equivalent": True, "correctData": True, "identity": True,
                "timedOut": mode == "timeout"}
    if mode == "timeout":
        expected.update(result="timeout", attempts=Distance(3, 5), elapsedUS=Distance(425000, 900000),
                        exhaustion=True)
    else:
        attempts = {"baseline": 2, "disabled": 1, "permanent": 1}.get(mode, COUNT + 1)
        faults = min(attempts, COUNT)
        outcome = {"permanent": "permanent", "baseline": "retryable", "disabled": "retryable",
                   "duplicate": "duplicate"}.get(mode, "ok")
        expected.update(result=outcome, attempts=attempts, errors=[code] * faults, faults=faults,
                        elapsedUS=Distance(faults * (DELAY - 15) * 1000, 3000000))
    label = command + "_" + mode
    step = Check(command, req, ("client.retry_budget_" + label,), Contains(expected))
    return Program("retry_budget_" + label, (step,), server_faults.PROFILE, SUITE, 0)


def histories():
    return [history(cmd, mode) for cmd in ("find", "insert") for mode in MODES] + [history("insert", "duplicate")]
