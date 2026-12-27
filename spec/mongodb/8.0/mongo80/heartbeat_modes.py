"""C background monitoring on MongoDB 8.0 with isolated process environments."""

from dataclasses import dataclass

from . import stable_client, topology_events
from .client import Call, ClientHistory, ComparedCall
from .terms import Contains, ElapsedMillis, Kind, ok, require, same_pattern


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
    mode: str | None = "auto"
    heartbeat_ms: int | None = None
    environment: str | None = None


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


FAAS = {
    "lambda": {"AWS_EXECUTION_ENV": "AWS_Lambda_provided"},
    "runtime": {"AWS_LAMBDA_RUNTIME_API": "local"},
    "azure": {"FUNCTIONS_WORKER_RUNTIME": "custom"},
    "vercel": {"VERCEL": "1"},
    "service": {"K_SERVICE": "fixture"},
    "combined": {"AWS_EXECUTION_ENV": "AWS_Lambda_provided", "VERCEL": "1"},
    "conflict": {"FUNCTIONS_WORKER_RUNTIME": "custom", "K_SERVICE": "fixture"},
    "unrelated": {"AWS_EXECUTION_ENV": "EC2"},
    "function": {"FUNCTION_NAME": "fixture"},
}
CONFIG = "client.faas_monitor"
WRITES = "client.faas_writes"
QUIET = "client.faas_poll"
STREAM = "client.faas_stream"
FUNCTION = "client.faas_function"
RELEASE = "client.faas_service_only"


def workload(name):
    key = {"_id": 1}
    for command in ({"insert": name, "documents": [key]},
                    {"delete": name, "deletes": [{"q": key, "limit": 1}]}):
        op = next(iter(command))
        request = {"api": "mongoc_database_command_simple", "database": DATABASE, "command": command}
        event = {"name": op, "database": DATABASE, "operationId": Kind.INT64, "command": Contains(command)}
        result = Contains({"success": True, "events": [event], "logs": [], "reply": ok(n=1)}, ("error",))
        yield stable_client.annotate(Call(("client.monitor", WRITES), op, request, result), None)


def function_history(env, mode):
    require(env in FAAS and mode in (None, "auto", "poll", "stream"), "a function monitoring profile")
    local = topology_events.control
    name = "monitor_" + env + "_" + (mode or "omitted")
    calls = [local("new_with_error", CONFIG), local("set_error_api", CONFIG),
             local("set_apm_callbacks", CONFIG, observeHeartbeats=True),
             local("pop", CONFIG, deferWait=True), *workload(name)]
    automatic = mode in (None, "auto")
    streaming = mode == "stream" or (automatic and env in ("conflict", "unrelated"))
    split = automatic and env == "function"

    def finish(awaited, rule):
        sequence = [{START: False}, {SUCCESS: False}, {START: awaited}]
        return (local("push", rule, {"discovery": sequence}, waitFor="started", count=2, prefix=3),
                local("destroy", rule, {"anyAwaited": awaited}, summarizeHeartbeats=True))

    # Keep the handshake document's FUNCTION_NAME alternative independent
    # of the release's K_SERVICE-only detector.
    if split:
        for primary, other in zip(finish(False, FUNCTION), finish(True, RELEASE), strict=True):
            calls.append(ComparedCall.alongside(primary, RELEASE, other.expect))
    else:
        calls.extend(finish(streaming, STREAM if streaming else QUIET))
    return Monitor("driver-" + name, tuple(calls), mode=mode, heartbeat_ms=500, environment=env)


def functions():
    return [function_history(env, mode) for env in FAAS for mode in (None, "auto", "poll", "stream")]


def independent(plan, index):
    # Both monitor observations were captured before checking either
    # result. Destruction cannot depend on a value from pool_push.
    return (type(plan) is Monitor and type(index) is int and index in (7, 8)
            and plan.environment == "function" and plan.mode in (None, "auto")
            and same_pattern(plan, function_history("function", plan.mode)))


def histories():
    return [*(history(index) for index in MODES), *functions()]
