"""Public CMAP witnesses for sites with a separate libmongoc program."""

from . import monitor_recovery as recovery, runner_cases
from .pool_events import Check, Program, pair
from .terms import Bind, Kind, Labels, Ref, require

READY = "connectionReadyEvent"
TAKE = "connectionCheckedOutEvent"
GIVE = "connectionCheckedInEvent"
IDLE = "client.pool_idle"
SUBSCRIBE = "client.pool_ready"
CLEAR = "poolClearedEvent"
APPLICATION = "client.pool_application"
ORDER = "client.pool_before_return"
HANDSHAKE = "client.pool_checkout"
LABELS = ("SystemOverloadedError", "RetryableError")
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


def network(suite):
    """Measure the pool effects of the published application and greeting faults."""
    checkout = suite in recovery.CHECKOUT
    case = recovery.checkout(suite) if checkout else recovery.application(suite)
    options = {"appname": case.application, "retryWrites": False}
    command = case.steps[5].command
    if command == "find":
        options["retryReads"] = False
    if case.socket_ms:
        options["socketTimeoutMS"] = case.socket_ms
    initial = [{"_id": 1}, {"_id": 2}]
    collection = "find-network-error" if suite == recovery.POOL else suite
    request = {"options": options, "initial": initial, "collection": collection,
               "fault": dict(case.action), "intercept": "hello" if checkout else command}
    if command == "find":
        request["query"] = {"_id": 1}
    else:
        request["documents"] = [{"_id": 3}, {"_id": 4}]
    expected = {"failed": True, "faults": 1, "outcome": initial}
    if checkout:
        rule = HANDSHAKE
        options.update(heartbeatFrequencyMS=case.heartbeat_ms, serverMonitoringMode="poll")
        if case.socket_ms:
            options["connectTimeoutMS"] = case.connect_ms
        request["collection"] = ("backpressure-network-timeout-error" if case.socket_ms
                                 else "backpressure-network-error-fail")
        request["discovery"] = "RSPrimary" if case.profile == "replica" else "Standalone"
        expected.update(commands=[], labels=Labels(LABELS), cmap=[], ready=True)
    else:
        request["times"] = 1
        commands = pair(command, False)
        expected["commands"] = commands
        if suite == recovery.POOL:
            rule = ORDER
            request["wait"] = [CLEAR, GIVE]
            expected["cmap"] = [CLEAR, GIVE]
        else:
            rule = APPLICATION
            if case.socket_ms:
                additional = [{"_id": 3}]
                expected["cmap"] = []
            else:
                additional = [{"_id": 5}, {"_id": 6}]
                request["wait"] = ["Unknown", CLEAR]
                expected["cmap"] = [CLEAR]
            request["recovery"] = additional
            expected.update(recovered=True, outcome=initial + additional)
            commands.extend(pair("insert", True))
    return Program("pool-" + suite, (Check(command, request, (rule,), expected),),
                   case.profile, recovery.ROOT + suite, 0)


def recoveries():
    return [network(s) for s in (*recovery.APPLICATION, *recovery.CHECKOUT)]


def histories():
    return [runner(*key) for key in RUNNER] + recoveries()
