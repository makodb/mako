"""C background monitoring on a non-serverless MongoDB 8.0 deployment."""

from dataclasses import dataclass

from . import stable_client, topology_events
from .client import Call, ClientHistory
from .terms import Contains, ElapsedMillis, Kind, ok, require


SUITE = topology_events.ROOT + "serverMonitoringMode"
START = "mongoc_apm_server_heartbeat_started_get_awaited"
SUCCESS = "mongoc_apm_server_heartbeat_succeeded_get_awaited"
OBSERVE = "client.heartbeat_open"
COMMAND = "client.heartbeat_ping"
AWAIT = "client.heartbeat_await"
POLL = "client.heartbeat_poll"
INTERVAL = "client.heartbeat_interval"
MODES = {0: ("auto", None), 2: ("stream", None), 4: ("poll", 500), 5: ("poll", 1000000)}
DATABASE = "sdam-tests"


@dataclass(frozen=True)
class Monitor(ClientHistory):
    mode: str = "auto"
    heartbeat_ms: int | None = None


def ping():
    command = {"ping": 1}
    request = {"api": "mongoc_database_command_simple", "database": DATABASE, "command": command}
    started = {"name": "ping", "database": DATABASE, "operationId": Kind.INT64, "command": Contains(command)}
    result = Contains({"success": True, "events": [started], "logs": [], "reply": ok()}, ("error",))
    return stable_client.annotate(Call(("client.monitor", COMMAND), "ping", request, result), None)


def history(index):
    require(type(index) is int and index in MODES, "ordinary 8.0 monitor")
    mode, frequency = MODES[index]
    local = topology_events.control
    calls = [local("new_with_error", OBSERVE), local("set_error_api", OBSERVE),
             local("set_apm_callbacks", OBSERVE, observeHeartbeats=True),
             local("pop", OBSERVE, deferWait=True)]
    prefix = [{START: False}, {SUCCESS: False}]
    if index == 5:
        # Start a separate interval only after a successful heartbeat.
        fields = {"discovery": prefix, "heartbeatStarts": 1, "elapsedMS": ElapsedMillis(500)}
        calls.append(local("push", INTERVAL, fields, waitFor="succeeded", count=1, prefix=2, waitMS=500))
    else:
        calls.append(ping())
        streaming = mode != "poll"
        fields = {"discovery": [*prefix, {START: streaming}]}
        calls.append(local("push", AWAIT if streaming else POLL, fields, waitFor="started", count=2, prefix=3))
    calls.append(local("destroy", OBSERVE))
    return Monitor("driver-monitor-" + mode + "-" + str(index), tuple(calls), mode=mode, heartbeat_ms=frequency)


def histories():
    return [history(index) for index in MODES]
