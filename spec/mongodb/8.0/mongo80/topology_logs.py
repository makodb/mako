"""Structured topology log lifetimes and monitored heartbeat messages."""

from dataclasses import dataclass, replace

from . import command_logs as log, replica, topology_events as events
from .terms import Bind, Contains, Elements, IfPresent, Kind, Ref, ok, require


ROOT = events.ROOT + "logging-"
OPEN = "Starting topology monitoring"
CLOSE = "Stopped topology monitoring"
JOIN = "Starting server monitoring"
LEAVE = "Stopped server monitoring"
CHANGE = "Topology description changed"
START = "Server heartbeat started"
SUCCESS = "Server heartbeat succeeded"
FAIL = "Server heartbeat failed"
HEARTBEATS = [START, SUCCESS, FAIL]
LIFETIME = "client.topology_logs"
HEALTHY = "client.heartbeat_logs"
GET_MESSAGE = log.ENTRY + "get_message_string"


@dataclass(frozen=True)
class Journal(events.Lifecycle):
    application: str | None = None


def entry(label, identity):
    fields = {"message": label, "topologyId": identity}
    parsed = {}
    if label in (JOIN, LEAVE, *HEARTBEATS):
        fields.update(serverHost=Kind.NONEMPTY, serverPort=Kind.POSITIVE)
    if label in HEARTBEATS:
        # The public C runner explicitly excludes the driver ID. Monitor
        # descriptions can also start without a server connection identifier.
        fields.update(awaited=Kind.BOOLEAN, driverConnectionId=IfPresent(Kind.INTEGER),
                      serverConnectionId=IfPresent(Kind.INTEGER))
        if label != START:
            fields["durationMS"] = Kind.NONNEGATIVE_NUMBER
        if label == SUCCESS:
            fields["reply"] = Kind.NONEMPTY
            parsed["reply"] = ok()
        if label == FAIL:
            fields["failure"] = Kind.DOCUMENT
    elif label == CHANGE:
        fields.update(previousDescription=Kind.NONEMPTY, newDescription=Kind.NONEMPTY)
    else:
        require(label in (OPEN, CLOSE, JOIN, LEAVE), "known topology log")
    calls = {log.ENTRY + "get_component": 1, log.COMPONENT: "topology",
             log.ENTRY + "get_level": 7, log.LEVEL: "Debug",
             GET_MESSAGE: label, log.DATA: Contains(fields)}
    return {"calls": calls, "parsed": parsed}


def install(rule):
    return events.control("set_structured_log_opts", rule, topologyLogs=True)


def lifecycle(name):
    base = events.history(name)
    count = base.steps[3].request["count"]
    ignored = HEARTBEATS.copy()
    labels = [OPEN, CHANGE]
    if name == "standalone":
        labels.append(JOIN)
    else:
        ignored.insert(0, JOIN)
    labels.extend([CHANGE] * (count - 1) + [LEAVE] * (count - 1) + [CHANGE, CLOSE])
    last = base.steps[-1]
    # Bind the ID from the public opening callback before reading any log.
    fields = {k: v for k, v in last.expect.fields.items() if k != "logs"}
    fields["logs"] = [entry(label, events.ID) for label in labels]
    destroy = replace(last, rules=(*last.rules, LIFETIME), request={**last.request, "ignoreMessages": ignored},
                      expect=replace(last.expect, fields=fields))
    steps = (*base.steps[:3], install(LIFETIME), *base.steps[3:-1], destroy)
    return Journal("driver-topology-logs-" + name, steps, base.profile)


def heartbeat_messages(name, count, failed=False):
    single = name == "standalone"
    if single:
        ignored = [CHANGE, CLOSE, LEAVE, CHANGE, JOIN, OPEN] + ([START, SUCCESS] if failed else [FAIL])
    else:
        ignored = [START, *([SUCCESS] if failed else []), JOIN, LEAVE, CHANGE]
    labels = ([] if failed else [START]) if single else [OPEN]
    labels.extend([FAIL if failed else SUCCESS] * count)
    messages = [entry(label, Ref("monitor", Kind.OBJECT_ID) if i else Bind("monitor", Kind.OBJECT_ID))
                for i, label in enumerate(labels)]
    return ignored, messages


def heartbeat_steps(name, rule, *, failed=False):
    count = 3 if name == "replicaset" and not failed else 1
    phase = "failed" if failed else "succeeded"
    ignored, messages = heartbeat_messages(name, count, failed)
    local = events.control
    return (local("new_with_error", rule), local("set_error_api", rule),
            local("set_apm_callbacks", rule, observeHeartbeats=True), install(rule),
            local("pop", rule, deferWait=True),
            local("push", rule, {"matchedBeats": Elements(Kind.BOOLEAN, minimum=count)}, waitFor=phase, count=count),
            local("destroy", rule, {"logs": messages}, ignoreMessages=ignored, prefixMessages=len(messages)))


def successful(name):
    profile = replica.ROUTER if name == "sharded" else events.PROFILES[name]
    return Journal("driver-heartbeat-logs-" + name, heartbeat_steps(name, HEALTHY), profile)


def histories():
    return [program(name) for name in events.PROFILES for program in (lifecycle, successful)]
