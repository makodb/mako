"""Public CMAP witnesses for sites with a separate libmongoc program."""

from . import runner_cases
from .pool_events import Check, Program
from .terms import Bind, Kind, Ref, require

READY = "connectionReadyEvent"
TAKE = "connectionCheckedOutEvent"
GIVE = "connectionCheckedInEvent"
IDLE = "client.pool_idle"
SUBSCRIBE = "client.pool_ready"
RUNNER = ((runner_cases.IDLE, 0), (runner_cases.CMAP, 0), (runner_cases.TYPE, 0), (runner_cases.TYPE, 1))


def runner(suite, index):
    require(type(index) is int and (suite, index) in RUNNER, "reviewed CMAP subscription")
    connection = Bind("first", Kind.POSITIVE)
    same = Ref("first", Kind.POSITIVE)
    if suite == runner_cases.IDLE:
        # Exercise the same listener after taking the idle snapshot.
        request = {"control": {"ping": 1}}
        events = [{TAKE: {"id": connection}}, {GIVE: {"id": same}}]
        expected = {"before": 0, "control": True, "activity": events, "after": 0}
        check = Check("ping", request, (IDLE,), expected)
    else:
        channels = suite == runner_cases.TYPE
        doc = {"_id": 1} if channels else {"x": 1}
        request = {"database": runner_cases.DATABASE, "collection": "coll0", "document": doc,
                   "observe": ["commandStartedEvent", READY] if channels else [READY, TAKE, GIVE]}
        events = [{READY: {"id": connection}}]
        expected = {"acknowledged": True, "cmap": events}
        if channels:
            expected["commands"] = [{"commandStartedEvent": {"commandName": "insert",
                                     "command": {"insert": "coll0", "documents": [doc]}}}]
        else:
            events.extend([{TAKE: {"id": same}}, {GIVE: {"id": same}}])
        check = Check("insert", request, (SUBSCRIBE,), expected)
    return Program(f"pool-runner-{suite}-{index}", (check,), "standalone", "unified/" + suite, index)


def histories():
    return [runner(*key) for key in RUNNER]
