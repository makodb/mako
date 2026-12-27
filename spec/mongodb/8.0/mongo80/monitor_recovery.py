"""Published discovery and application faults on private C pools."""

from dataclasses import dataclass, replace

from . import crud_programs, retry_writes, stable_client, topology_events
from .client import Client, ClientHistory, ComparedCall
from .terms import OneOf
from .terms import Bind, Contains, DifferentFrom, ElapsedMillis, Elements, Kind, Labels, Ref, require


ROOT = topology_events.ROOT
COMMAND = "hello-command-error"
NETWORK = "hello-network-error"
TIMEOUT = "hello-timeout"
UNLIMITED = "connectTimeoutMS"
DATABASE = "sdam-tests"
INITIAL = "client.monitor_recovery"
LIVE = "client.monitor_extended"
WRITE = "client.monitor_write"
READ = "client.monitor_readback"
READY = "client.monitor_ready"
RECOVER = "client.monitor_later"
ZERO = "client.monitor_zero"
INTEGRATION = "client.monitor_integration"
DIAGNOSTICS = "client.monitor_error_change"
EXACT = "client.monitor_single_unknown"
SHORT = ((COMMAND, 0), (NETWORK, 1), (TIMEOUT, 1))
DROP = "client.application_disconnect"
SLOW = "client.application_timeout"
POOL = "pool-clear-application-error"
PRESSURE = "client.application_handshake"
SHUTDOWN = "client.concurrent_shutdown"
CANCEL = "client.cancel_probe"
CANCEL_SUITE = "cancel-server-check"
QUEUE = "client.pool_waiters"
QUEUE_SUITE = "pool-cleared-error"
PAIRS = {"find-shutdown-error": ("shutdownErrorFindTest", "find"),
         "insert-shutdown-error": ("shutdownErrorInsertTest", "insert")}
CHECKOUT = {f"backpressure-network-{failure}-fail-{topology}": (failure, topology)
            for failure in ("error", "timeout") for topology in ("single", "replicaset")}
APPLICATION = {"find-network-error": ("findNetworkErrorTest", "find", 0),
               "insert-network-error": ("insertNetworkErrorTest", "insert", 0),
               "find-network-timeout-error": ("findNetworkTimeoutErrorTest", "find", 250),
               POOL: ("findNetworkErrorTest", "find", 0)}
CASES = {(COMMAND, 0): ("commandErrorHandshakeTest", 4, {"closeConnection": False, "errorCode": 91}),
         (NETWORK, 0): ("networkErrorHandshakeTest", 2, {"closeConnection": True}),
         (TIMEOUT, 0): ("timeoutMonitorHandshakeTest", 2, {"blockConnection": True, "blockTimeMS": 1000}),
         (TIMEOUT, 2): ("extendsTimeoutTest", 0, {})}
LATER = {(COMMAND, 1): ("commandErrorCheckTest", 1000, 2,
                        {"closeConnection": False, "blockConnection": True, "blockTimeMS": 750, "errorCode": 91}),
         (NETWORK, 1): ("networkErrorCheckTest", 250, 4, {"closeConnection": True}),
         (TIMEOUT, 1): ("timeoutMonitorCheckTest", 750, 4, {"blockConnection": True, "blockTimeMS": 1000}),
         (UNLIMITED, 0): ("connectTimeoutMS=0", 0, 2, {"blockConnection": True, "blockTimeMS": 550})}


@dataclass(frozen=True)
class Recovery(ClientHistory):
    application: str = ""
    times: int = 0
    action: tuple = ()
    connect_ms: int = 250
    heartbeat_ms: int = 500
    after_insert: bool = False
    intercept: str = ""
    socket_ms: int = 0
    checkout: bool = False
    cancel_check: bool = False
    queued: bool = False


def uri(app, connect_ms=250, heartbeat_ms=500):
    return {"retryWrites": False, "connectTimeoutMS": connect_ms, "heartbeatFrequencyMS": heartbeat_ms, "appname": app}


def interrupt(action):
    result = {"code": action["errorCode"]} if "errorCode" in action else {}
    if action.get("closeConnection"):
        result["closed"] = True
    if "blockTimeMS" in action:
        result["elapsedMS"] = ElapsedMillis(action["blockTimeMS"])
    return result


def pooled(c, rule, *, wait=0):
    call = stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)
    event, = call.expect.fields["events"]
    fields = {**call.expect.fields, "events": [{**event, "operationId": Kind.INT64}], "logs": []}
    request = call.request
    if wait:
        fields["elapsedMS"] = ElapsedMillis(wait)
        request = {**request, "observeIntervalMS": wait}
    return replace(call, request=request, expect=replace(call.expect, fields=fields), rules=(*call.rules, rule))


def write(c, n, *, wait=0):
    c.insert([{"_id": n}, {"_id": n + 1}], many=True)
    return pooled(c, WRITE, wait=wait)


def prepare(c, docs=()):
    crud_programs.seed(c, docs)
    return stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)


def readback(c):
    c.find({}, sort={"_id": 1})
    step = stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)
    return replace(step, rules=(*step.rules, READ))


def history(suite, index, *, integration=False):
    require(type(index) is int and (suite, index) in CASES, "reviewed monitor schedule")
    app, times, action = CASES[suite, index]
    require(not integration or (suite, index) in SHORT, "legacy handshake counts")
    if integration:
        times = 2
    c = Client("monitor_" + suite.replace("-", "_") + "_" + str(index) + ("_integration" if integration else ""))
    control = topology_events.control
    calls = [prepare(c), control("new_with_error", READY), control("set_error_api", READY),
             control("set_apm_callbacks", READY, monitorRecovery=True)]
    server = {"type": Kind.NONEMPTY}
    if times:
        wait = {"descriptions": Elements(server, minimum=1, some={"type": "Unknown"})}
        calls.append(control("pop", INITIAL, wait, waitFor="unknown", count=1))
        calls.append(write(c, 1))
        outcome = {"greetingFaults": [interrupt(action) for _ in range(times)],
                   "descriptions": Elements(server, minimum=2, some={"type": "Standalone"}),
                   "writeConnections": [Kind.POSITIVE]}
        calls.append(control("push", INTEGRATION if integration else INITIAL, outcome, snapshotMonitor=True))
    else:
        wait = {"descriptions": Elements(server, minimum=1, some={"type": "Standalone"})}
        calls.extend([control("pop", LIVE, wait, waitFor="topology", count=2),
                      write(c, 1, wait=2000), write(c, 3)])
        outcome = {"greetingFaults": [], "unknownCount": 0, "awaitedChecks": Kind.POSITIVE,
                   "writeConnections": [Bind("socket", Kind.POSITIVE), Ref("socket", Kind.POSITIVE)]}
        calls.append(control("push", LIVE, outcome, snapshotMonitor=True))
    calls.extend([control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), application=app, times=times, action=tuple(action.items()))


def heartbeat_errors():
    """For two failed checks of one standalone, distinguish changes of error from changes of type."""
    return OneOf(tuple({"failures": 2, "compared": 2, "different": different, "fromStandalone": 1,
                        "fromUnknown": int(different), "unknownCount": 1 + int(different)}
                       for different in (False, True)))


def later(suite, index, *, integration=False):
    """Interrupt an active monitoring stream after the first acknowledged batch."""
    require(type(index) is int and (suite, index) in LATER, "published monitor check")
    app, timeout, times, action = LATER[suite, index]
    require(not integration or (suite, index) in SHORT, "legacy server check counts")
    if integration:
        times = 2
    c = Client("monitor_" + suite.replace("-", "_") + "_" + str(index) + ("_integration" if integration else ""))
    control = topology_events.control
    server = {"type": Kind.NONEMPTY}
    ready = {"descriptions": Elements(server, minimum=1, some={"type": "Standalone"})}
    calls = [prepare(c), control("new_with_error", READY), control("set_error_api", READY),
             control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", READY, ready, waitFor="topology", count=2)]
    first = Bind("socket", Kind.POSITIVE)
    if suite == UNLIMITED:
        calls.append(write(c, 1, wait=750))
        # The bounded observation may finish before both injected delays are consumed.
        fields = {"greetingFaults": Elements(interrupt(action), minimum=1), "unknownCount": 0,
                  "writeConnections": [first, Ref("socket", Kind.POSITIVE)]}
        rule = ZERO
    else:
        calls.extend([write(c, 1), control("push", RECOVER),
                      control("pop", RECOVER, {"descriptions": Elements(server, minimum=2, some={"type": "Unknown"})},
                              waitFor="unknown", count=1)])
        fields = {"greetingFaults": [interrupt(action) for _ in range(times)],
                  "writeConnections": [first, Bind("replacement", Kind.POSITIVE, fresh=True)],
                  "unknownCount": 1 if suite == COMMAND else Kind.POSITIVE}
        rule = INTEGRATION if integration else RECOVER
    if integration and suite == TIMEOUT:
        callbacks = calls[3]
        calls[3] = replace(callbacks, request={**callbacks.request, "compareMonitorErrors": True})
        del fields["unknownCount"]
        fields["heartbeatErrors"] = heartbeat_errors()
        snapshot = control("push", DIAGNOSTICS, fields, snapshotMonitor=True)
        # Preserve the earlier exact count on this same snapshot, including
        # when its two errors differ. A disagreement cannot erase readback.
        published = Contains({"heartbeatErrors": Contains({"unknownCount": 1})})
        snapshot = ComparedCall.alongside(snapshot, EXACT, published)
    else:
        snapshot = control("push", rule, fields, snapshotMonitor=True)
    calls.extend([write(c, 3), snapshot, control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), application=app, times=times, action=tuple(action.items()),
                    connect_ms=timeout, after_insert=True)


def failed(c, command, rule):
    # Derive the input from a speculative operation. Discard its state
    # because the interruption is before dispatch to the collection.
    attempt = Client(c.name)
    attempt.data = dict(c.data)
    if command == "find":
        attempt.find({"_id": 1})
    else:
        attempt.insert([{"_id": 3}, {"_id": 4}], many=True)
    op = pooled(attempt, rule)
    fields = {"success": False, "logs": [], "events": op.expect.fields["events"],
              "error": Contains({"streamSocket": True, "message": Kind.NONEMPTY})}
    if command == "find":
        fields["rows"] = []
    return replace(op, expect=Contains(fields))


def application(suite):
    require(suite in APPLICATION, "published application error")
    app, command, timeout = APPLICATION[suite]
    rule = SLOW if timeout else DROP
    c = Client("monitor_" + suite.replace("-", "_"))
    control = topology_events.control
    server = {"type": Kind.NONEMPTY}
    ready = {"descriptions": Elements(server, minimum=1, some={"type": "Standalone"})}
    calls = [prepare(c, [{"_id": 1}, {"_id": 2}]), control("new_with_error", READY),
             control("set_error_api", READY), control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", READY, ready, waitFor="topology", count=2), failed(c, command, rule)]
    action = {"blockConnection": True, "blockTimeMS": 500} if timeout else {"closeConnection": True}
    sockets = [{"command": command, "socket": Bind("failed", Kind.POSITIVE)}]
    snapshot = {"applicationFaults": [interrupt(action)], "operations": sockets,
                "unknownCount": 0 if timeout else 1}
    if not timeout:
        wait = {"descriptions": Elements(server, minimum=2, some={"type": "Unknown"})}
        calls.extend([control("push", rule), control("pop", rule, wait, waitFor="unknown", count=1)])
    if suite != POOL:
        if timeout:
            c.insert([{"_id": 3}])
            calls.append(pooled(c, rule))
        else:
            calls.append(write(c, 5))
        sockets.append({"command": "insert", "socket": Bind("replacement", Kind.POSITIVE, fresh=True)})
    calls.extend([control("push", rule, snapshot, snapshotMonitor=True), control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), application=app, times=1, action=tuple(action.items()),
                    intercept=command, socket_ms=timeout)


def checkout(suite):
    """Allow monitor discovery, then interrupt the first application handshake."""
    require(suite in CHECKOUT, "published overload handshake")
    failure, topology = CHECKOUT[suite]
    timeout = failure == "timeout"
    app = "backpressureNetworkTimeoutErrorTest" if timeout else "backpressureNetworkErrorFailTest"
    action = {"blockConnection": True, "blockTimeMS": 500} if timeout else {"closeConnection": True}
    c = Client("monitor_" + suite.replace("-", "_"))
    control = topology_events.control
    kind = "RSPrimary" if topology == "replicaset" else "Standalone"
    ready = {"descriptions": Elements({"type": Kind.NONEMPTY}, minimum=1, some={"type": kind})}
    calls = [prepare(c, [{"_id": 1}, {"_id": 2}]), control("new_with_error", READY),
             control("set_error_api", READY), control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", PRESSURE, ready, waitFor="topology", count=2)]
    attempt = failed(c, "insert", PRESSURE)
    labels = Labels(("SystemOverloadedError", "RetryableError"))
    outcome = Contains({"success": False, "events": [], "logs": [], "error": Contains({"message": Kind.NONEMPTY}),
                        "reply": Contains({"errorLabels": labels})})
    snapshot = {"greetingFaults": [interrupt(action)], "writeConnections": [], "unknownCount": 0,
                "accepted": 3, "rttPoll": True, "awaitedChecks": 0}
    calls.extend([replace(attempt, expect=outcome, rules=(PRESSURE,)),
                  control("push", PRESSURE, snapshot, snapshotMonitor=True),
                  control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), profile="replica" if topology == "replicaset" else "standalone",
                    application=app, times=1, action=tuple(action.items()), heartbeat_ms=1000000,
                    connect_ms=250 if timeout else 10000, socket_ms=250 if timeout else 0, checkout=True)


def rejected(c, command, number):
    """Construct one worker's request and local error without applying a write."""
    worker = Client(c.name)
    worker.data = dict(c.data)
    if command == "find":
        worker.find({"_id": 1})
    else:
        worker.insert([{"_id": number}])
    step = pooled(worker, SHUTDOWN)
    fields = {"success": False, "events": step.expect.fields["events"],
              "error": Contains({"domain": "server", "code": 91, "message": Kind.NONEMPTY})}
    if command == "find":
        fields["rows"] = []
    return replace(step, expect=Contains(fields))


def shutdown(suite):
    require(suite in PAIRS, "published concurrent shutdown")
    app, command = PAIRS[suite]
    c = Client("monitor_" + suite.replace("-", "_"))
    control = topology_events.control
    action = {"errorCode": 91, "blockConnection": True, "blockTimeMS": 500}
    server = {"type": Kind.NONEMPTY}
    ready = {"descriptions": Elements(server, minimum=1, some={"type": "Standalone"})}
    calls = [prepare(c), control("new_with_error", READY), control("set_error_api", READY),
             control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", READY, ready, waitFor="topology", count=2)]
    c.insert([{"_id": 1}])
    calls.append(pooled(c, SHUTDOWN))
    first, second = (rejected(c, command, n) for n in (2, 3))
    pair = replace(first, request={**first.request, "pairedCall": second.request},
                   expect=Contains({**first.expect.fields, "logs": [], "pairedResult": second.expect}))
    wait = {"descriptions": Elements(server, minimum=2, some={"type": "Unknown"})}
    calls.extend([pair, control("push", SHUTDOWN),
                  control("pop", SHUTDOWN, wait, waitFor="unknown", count=1)])
    c.insert([{"_id": 4}])
    calls.append(pooled(c, SHUTDOWN))
    snapshot = {"unknownCount": 1, "overlap": True, "applicationFaults": [interrupt(action) for _ in range(2)],
                "operations": [{"command": "insert", "socket": Kind.POSITIVE},
                               {"command": command, "socket": Bind("faultA", Kind.POSITIVE)},
                               {"command": command, "socket": Bind("faultB", Kind.POSITIVE, fresh=True)},
                               {"command": "insert", "socket": Bind("recovered", Kind.POSITIVE, fresh=True)}]}
    calls.extend([control("push", SHUTDOWN, snapshot, snapshotMonitor=True), control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), application=app, times=2, action=tuple(action.items()),
                    intercept=command, after_insert=True)


def retry_insert(c, number, previous, *, retry=False, rule=CANCEL):
    c.insert([{"_id": number}])
    call = pooled(c, rule)
    event, = call.expect.fields["events"]
    suffix = str(number)
    attempts = [retry_writes.attempt(event, suffix=suffix, prior=previous)]
    if retry:
        attempts.append(retry_writes.attempt(event, reference=True, suffix=suffix, prior=previous))
    previous.append((Ref("writeSession" + suffix, Kind.UUID4), Ref("writeNumber" + suffix)))
    return replace(call, expect=replace(call.expect, fields={**call.expect.fields, "events": attempts}))


def cancel():
    """Close the second write while the replica monitor is awaiting hello."""
    c = Client("monitor_cancel_server_check")
    control = topology_events.control
    server = {"type": Kind.NONEMPTY}
    ready = {"descriptions": Elements(server, minimum=1, some={"type": "RSPrimary"})}
    wait = {"descriptions": Elements(server, minimum=2, some={"type": "Unknown"})}
    prior = []
    calls = [prepare(c), control("new_with_error", READY), control("set_error_api", READY),
             control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", READY, ready, waitFor="topology", count=2),
             retry_insert(c, 1, prior), retry_insert(c, 2, prior, retry=True), control("push", CANCEL),
             control("pop", CANCEL, wait, waitFor="unknown", count=1), retry_insert(c, 3, prior)]
    operations = [{"command": "insert", "socket": socket}
                  for socket in (Kind.POSITIVE, Bind("failed", Kind.POSITIVE),
                                 Bind("replacement", DifferentFrom(Ref("failed", Kind.POSITIVE))), Kind.POSITIVE)]
    snapshot = {"unknownCount": 1, "awaitedChecks": Kind.POSITIVE, "cancelledBeforeRetry": True,
                "operations": operations, "applicationFaults": [{"closed": True}]}
    calls.extend([control("push", CANCEL, snapshot, snapshotMonitor=True), control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), profile="replica", retry_writes=True,
                    application="cancelServerCheckTest", times=1, action=(("closeConnection", True),),
                    heartbeat_ms=10000, connect_ms=10000, intercept="insert", after_insert=True, cancel_check=True)


def queue():
    """Six borrowers compete for a single application client during recovery."""
    c = Client("monitor_pool_cleared_error")
    control = topology_events.control
    action = {"closeConnection": True, "blockConnection": True, "blockTimeMS": 100}
    server = {"type": Kind.NONEMPTY}
    ready = {"descriptions": Elements(server, minimum=1, some={"type": "RSPrimary"})}
    wait = {"descriptions": Elements(server, minimum=2, some={"type": "Unknown"})}
    prior = []
    calls = [prepare(c), control("new_with_error", READY), control("set_error_api", READY),
             control("set_apm_callbacks", READY, monitorRecovery=True),
             control("pop", READY, ready, waitFor="topology", count=2), retry_insert(c, 1, prior, rule=QUEUE)]
    first = retry_insert(c, 2, prior, retry=True, rule=QUEUE)
    # The waiting threads may acquire the client in any order. Each
    # worker checks its own statement and acknowledgement independently.
    queued = [retry_insert(c, n, [], rule=QUEUE) for n in range(3, 8)]
    outcomes = [replace(q.expect, fields={k: v for k, v in q.expect.fields.items() if k != "logs"}) for q in queued]
    fields = {**first.expect.fields, "checkoutStarts": len(queued), "queuedResults": outcomes}
    calls.extend([replace(first, request={**first.request, "queuedCalls": [q.request for q in queued]},
                          expect=replace(first.expect, fields=fields)),
                  control("pop", QUEUE, wait, waitFor="unknown", count=1), retry_insert(c, 8, [], rule=QUEUE)])
    original = Bind("original", Kind.POSITIVE)
    replacement = Bind("replacement", DifferentFrom(Ref(original.name, Kind.POSITIVE)))
    sockets = [original, Ref(original.name), replacement] + [Ref(replacement.name)] * 6
    snapshot = {"unknownCount": 1, "operations": [{"command": "insert", "socket": s} for s in sockets],
                "applicationFaults": [interrupt(action)]}
    calls.extend([control("push", QUEUE, snapshot, snapshotMonitor=True), control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), profile="replica", retry_writes=True,
                    application="poolClearedErrorTest", times=1, action=tuple(action.items()), connect_ms=10000,
                    heartbeat_ms=10000, intercept="insert", after_insert=True, queued=True)


def integration(suite, index):
    require((suite, index) in SHORT, "distinct integration schedule")
    return (history if not index else later)(suite, index, integration=True)


def histories():
    return ([history(*key) for key in CASES] + [later(*key) for key in LATER]
            + [integration(*key) for key in SHORT]
            + [application(suite) for suite in APPLICATION] + [checkout(suite) for suite in CHECKOUT]
            + [shutdown(suite) for suite in PAIRS] + [cancel(), queue()])
