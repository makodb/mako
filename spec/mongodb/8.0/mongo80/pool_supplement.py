"""Supplemental CMAP witnesses for driver tests and the prose examples."""

from . import monitor_recovery as recovery, overload, primary_change, replica, runner_cases
from . import client_metadata, command_logs, discovery_logs, pool_logs, pool_recovery
from . import pool_prose
from .pool_events import Check, Program, pair
from .terms import Bind, DifferentFrom, Kind, Labels, Ref, require

CREATED = "connectionCreatedEvent"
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
RETURN = "client.pool_return_retry"
ELECTION = "client.pool_election"
OPEN = "client.pool_open"
METADATA = "client.pool_metadata"
METADATA_SUITE = "mongodb-handshake/metadata-not-propagated"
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


def retries():
    # There is no requirement to allocate a new connection for a retry.
    # Bind a fresh variable for each borrow and only compare within the pair.
    events = []
    for i in range(3):
        name = "borrow" + str(i)
        events.extend([{TAKE: {"id": Bind(name, Kind.POSITIVE)}}, {GIVE: {"id": Ref(name, Kind.POSITIVE)}}])
    request = {"database": overload.POOL, "collection": "coll", "query": {}, "intercept": "find",
               "fault": {"errorCode": 2, "errorLabels": list(overload.LABELS)}, "options": {}}
    expected = {"faults": 3, "code": 2, "labels": Labels(overload.LABELS), "cmap": events,
                "commands": pair("find", False) * 3}
    return Program("pool-overload-checkin", (Check("find", request, (RETURN,), expected),),
                   "replica", overload.PREFIX + overload.POOL, 0)


def election():
    fixture = primary_change.history(30)
    request = {"database": primary_change.DATABASE, "collection": "test-replSetStepDown",
               "initial": fixture.steps[0].request["documents"], "before": fixture.steps[5].request["documents"],
               "unfreeze": fixture.steps[7].request["command"], "stepDown": fixture.steps[8].request["command"],
               "timeoutMS": fixture.steps[9].request["timeoutMS"], "after": fixture.steps[10].request["documents"],
               "options": {"appname": fixture.application, "heartbeatFrequencyMS": fixture.heartbeat_ms,
                           "serverSelectionTimeoutMS": fixture.selection_ms, "w": "majority"}}
    old = Ref("original", Kind.POSITIVE)
    new = Ref("replacement", Kind.POSITIVE)
    expected = {"before": Bind(old.name, old.kind), "after": Bind(new.name, DifferentFrom(old)),
                "servers": [old, new], "commands": pair("insert", True) * 2,
                "cmap": [], "outcome": fixture.steps[-1].expect.fields["rows"]}
    return Program("pool-primary-change", (Check("replSetStepDown", request, (ELECTION,), expected),),
                   replica.VOTERS, primary_change.SUITE, 0)


def ping(metadata):
    """Check creation and readiness at the first ping, then optionally append driver metadata."""
    suite = METADATA_SUITE if metadata else command_logs.ROOT + discovery_logs.HANDSHAKE
    request = {"database": client_metadata.DATABASE if metadata else "logging-tests", "command": {"ping": 1}}
    if metadata:
        request["append"] = dict(zip(("name", "version", "platform"), client_metadata.WRAPPER, strict=True))
    connection = Ref("connection", Kind.POSITIVE)
    cmap = [{CREATED: {"id": Bind(connection.name, connection.kind)}}, {READY: {"id": connection}}]
    commands = []
    for _ in range(2 if metadata else 1):
        cmap.extend([{TAKE: {"id": connection}}, {GIVE: {"id": connection}}])
        commands.extend(pair("ping", True))
    check = Check("ping", request, (METADATA if metadata else OPEN,), {"cmap": cmap, "commands": commands})
    return Program("pool-" + suite.split("/")[-1], (check,), "standalone", suite, 0)


def histories():
    return [runner(*key) for key in RUNNER] + recoveries() + [
        retries(), election(), ping(False), ping(True), pool_recovery.streaming(), *pool_logs.histories(),
        *pool_prose.histories()]
