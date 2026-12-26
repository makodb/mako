"""A blocked first heartbeat on one mongos while the other becomes usable."""

from dataclasses import dataclass, replace

from . import heartbeat_modes, monitor_recovery, replica, selection_logs as log, topology_events
from .client import Client, ClientHistory
from .terms import Bind, IfPresent, Kind, Ref, require, same_pattern


PREFIX = "driver-monitor-progress-"
SUITE = "monitor-progress"
OPEN = "client.parallel_start"
SELECT = "client.parallel_select"
CONTINUE = "client.parallel_heartbeat"


@dataclass(frozen=True)
class Progress(ClientHistory):
    held: int = 0


def program(held, write):
    require(type(held) is int and held in (0, 1) and type(write) is bool, "stalled router and operation")
    control = topology_events.control
    calls = [control("new_with_error", OPEN), control("set_error_api", OPEN),
             control("set_apm_callbacks", OPEN, observeHeartbeats=True),
             control("set_structured_log_opts", OPEN, signalWait=True),
             control("pop", OPEN, deferWait=True)]
    label = ("insert" if write else "ping") + str(held)
    if write:
        c = Client("progress_" + label)
        c.insert([{"_id": 1}])
        step = monitor_recovery.pooled(c, SELECT)
    else:
        step = replace(heartbeat_modes.ping(), rules=("client.monitor", SELECT))
    event, = step.expect.fields["events"]
    operation = Ref("op", Kind.INT64)
    identifier = operation if write else IfPresent(operation)
    logs = [log.entry(msg, step.command, identifier) for msg in (log.BEGIN, log.WAIT, log.SUCCESS)]
    fields = {**step.expect.fields, "events": [{**event, "operationId": Bind(operation.name, operation.kind)}],
              "logs": logs, "duringHold": {"waiting": True, "application": [step.command], "blocked": True,
                                            "separateSocket": True}}
    calls.append(replace(step, expect=replace(step.expect, fields=fields)))
    start, success = {heartbeat_modes.START: False}, {heartbeat_modes.SUCCESS: False}
    # Both initial heartbeats start before either can receive a reply.
    # A new check on the available endpoint must complete before release.
    result = {"discovery": [start, start, success, start],
              "progress": {"secondPoll": True, "blocked": True, "commands": [step.command]}}
    calls.extend([control("push", CONTINUE, result, waitFor="succeeded", count=2, prefix=4),
                  control("destroy", CONTINUE)])
    return Progress(PREFIX + label, tuple(calls), replica.ROUTERS, held=held)


def histories():
    return [program(held, write) for held in (0, 1) for write in (True, False)]


def registered(plan):
    return type(plan) is Progress and any(same_pattern(plan, p) for p in histories())
