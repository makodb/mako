"""Catalog enumeration and retry budgets measured at the public API boundary."""

from . import fail_points, server_faults, server_retries
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, require


SUITE = "read-deadlines"
DB = "one_budget"
COLL = "readings"
READS = {"databases": "listDatabases", "names": "listDatabases", "collections": "listCollections",
         "indexes": "listIndexes", "find": "find"}
DELAY = 650
LIMIT = 200
BLOCKED = ("timeout", "infinite", "no_retry", "zero", "socket", "socket_once")


def history(method, mode):
    require(method in READS and mode in ("baseline", "again", *BLOCKED), "read deadline")
    command = READS[method]
    retry = mode in ("again", "baseline")
    require(retry or command == "listDatabases", "blocked enumeration")
    options = {"retryReads": True}
    data = {"blockConnection": True, "blockTimeMS": 80 if retry else DELAY}
    alternate = None
    if retry:
        data.update(errorCode=89)
        if mode == "again":
            options.update(timeoutMS=3000)
        passed = mode == "again"
        expected = {"result": "ok" if passed else "retryable", "attempts": 2 + int(passed),
                    "errors": [89, 89], "faults": 2, "valid": passed,
                    "elapsedUS": Distance(140000, 3000000), "budgetValid": True}
    else:
        short = mode == "timeout"
        legacy = mode in ("socket", "socket_once")
        if not legacy:
            options.update(timeoutMS=LIMIT if short else 0)
        if legacy or mode in ("infinite", "no_retry"):
            options.update(socketTimeoutMS=100)
        options["retryReads"] = mode not in ("no_retry", "socket_once")
        expected = {"result": "timeout" if short else "ok", "faults": 1, "attempts": 1,
                    "elapsedUS": Distance(100000, 500000) if short else Distance(600000, 3000000),
                    "valid": not short, "budgetValid": True}
        if legacy or mode in ("infinite", "no_retry"):
            again = options["retryReads"]
            control = {"result": "ok" if again else "timeout", "attempts": 1 + int(again), "faults": 1,
                       "elapsedUS": Distance(50000, 500000), "budgetValid": True, "valid": again,
                       "equivalent": True}
            if legacy:
                expected = control
            else:
                alternate = Contains(control)
    name = method + "_" + mode
    req = {"database": DB, "collection": COLL, "method": method, "options": options,
           "command": command, "install": server_retries.fail(command, 2 if retry else 1, **data),
           "off": server_faults.OFF}
    expected["equivalent"] = True
    step = Check(command, req, ("client.deadline_" + name,), Contains(expected))
    if alternate:
        step = ComparedCall.alongside(Call(step.rules, command, req, step.expect), "client.socket_" + name, alternate)
    return Program("read_deadline_" + name, (step,), fail_points.PROFILE, SUITE, tuple(READS).index(method))


def histories():
    return ([history(m, q) for m in READS for q in ("baseline", "again")]
            + [history(m, q) for m in ("databases", "names") for q in BLOCKED])
