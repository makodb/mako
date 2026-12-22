"""A private standalone C pool recovers from published hello failures."""

from dataclasses import dataclass, replace

from . import crud_programs, stable_client, topology_events
from .client import Client, ClientHistory
from .terms import Bind, Contains, ElapsedMillis, Elements, Kind, Ref, require


ROOT = topology_events.ROOT
COMMAND = "hello-command-error"
NETWORK = "hello-network-error"
TIMEOUT = "hello-timeout"
DATABASE = "sdam-tests"
INITIAL = "client.monitor_recovery"
LIVE = "client.monitor_extended"
WRITE = "client.monitor_write"
READ = "client.monitor_readback"
READY = "client.monitor_ready"
CASES = {(COMMAND, 0): ("commandErrorHandshakeTest", 4, {"closeConnection": False, "errorCode": 91}),
         (NETWORK, 0): ("networkErrorHandshakeTest", 2, {"closeConnection": True}),
         (TIMEOUT, 0): ("timeoutMonitorHandshakeTest", 2, {"blockConnection": True, "blockTimeMS": 1000}),
         (TIMEOUT, 2): ("extendsTimeoutTest", 0, {})}


@dataclass(frozen=True)
class Recovery(ClientHistory):
    application: str = ""
    times: int = 0
    action: tuple = ()
    connect_ms: int = 250
    heartbeat_ms: int = 500


def uri(app, connect_ms=250, heartbeat_ms=500):
    return {"retryWrites": False, "connectTimeoutMS": connect_ms, "heartbeatFrequencyMS": heartbeat_ms, "appname": app}


def interrupt(action):
    if action.get("closeConnection"):
        return {"closed": True}
    if "errorCode" in action:
        return {"code": action["errorCode"]}
    return {"elapsedMS": ElapsedMillis(action["blockTimeMS"])}


def write(c, n, *, wait=0):
    c.insert([{"_id": n}, {"_id": n + 1}], many=True)
    call = stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)
    event, = call.expect.fields["events"]
    fields = {**call.expect.fields, "events": [{**event, "operationId": Kind.INT64}], "logs": []}
    request = call.request
    if wait:
        fields["elapsedMS"] = ElapsedMillis(wait)
        request = {**request, "observeIntervalMS": wait}
    return replace(call, request=request, expect=replace(call.expect, fields=fields), rules=(*call.rules, WRITE))


def prepare(c):
    crud_programs.seed(c, [])
    return stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)


def readback(c):
    c.find({}, sort={"_id": 1})
    step = stable_client.annotate(crud_programs.located(c.calls.pop(), DATABASE), None)
    return replace(step, rules=(*step.rules, READ))


def history(suite, index):
    require(type(index) is int and (suite, index) in CASES, "reviewed monitor schedule")
    app, times, action = CASES[suite, index]
    c = Client("monitor_" + suite.replace("-", "_") + "_" + str(index))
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
        calls.append(control("push", INITIAL, outcome, snapshotMonitor=True))
    else:
        wait = {"descriptions": Elements(server, minimum=1, some={"type": "Standalone"})}
        calls.extend([control("pop", LIVE, wait, waitFor="topology", count=2),
                      write(c, 1, wait=2000), write(c, 3)])
        outcome = {"greetingFaults": [], "unknownCount": 0, "awaitedChecks": Kind.POSITIVE,
                   "writeConnections": [Bind("socket", Kind.POSITIVE), Ref("socket", Kind.POSITIVE)]}
        calls.append(control("push", LIVE, outcome, snapshotMonitor=True))
    calls.extend([control("destroy", READY), readback(c)])
    return Recovery("driver-" + c.collection, tuple(calls), application=app, times=times, action=tuple(action.items()))


def histories():
    return [history(*key) for key in CASES]
