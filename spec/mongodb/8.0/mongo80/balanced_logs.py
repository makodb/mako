"""Published C driver monitoring programs and separate balanced cursor controls."""

from dataclasses import replace

from . import balanced_cursor_faults, balanced_cursors, command_logs as log, replica, selection_logs as select
from . import topology_events as events, topology_logs as journal
from .terms import Bind, HexObjectId, Kind, Ref, require


SUITE = "balanced-logging"
PROFILE = replica.BALANCED
MODE = "LoadBalanced"
ROLE = "LoadBalancer"
SERVICE = Ref("callbackService", Kind.OBJECT_ID)
LIFETIME = "client.balance_lifetime"
CHOOSE = "client.balance_selection"
CORRELATE = "client.balance_log"
SOURCES = (events.ROOT + "loadbalanced" + events.LIFECYCLE, journal.ROOT + "loadbalanced",
           log.ROOT + log.SERVICE, "server_selection/logging/load-balanced")
INSERT = {"name": "insertOne", "arguments": {"document": {"x": 1}}}
FAIL = {"name": "find", "arguments": {"filter": {"$or": True}}}


def lifecycle(*, logs=False):
    # No heartbeat messages are excluded. A load balancer has a single
    # logical server and must not acquire a monitoring connection.
    phases = [{events.FIRST: Bind(events.ID.name, events.ID.kind)},
              events.transition("Unknown", MODE), events.transition(MODE, MODE),
              events.transition(MODE, "Unknown"), {events.LAST: events.ID}]
    wait = {"topologies": [{"type": MODE}, {"type": MODE}], "descriptions": [{"type": ROLE}]}
    calls = [events.control("new_with_error", events.OPEN), events.control("set_error_api", events.OPEN),
             events.control("set_apm_callbacks", events.OPEN, observeLifecycle=True)]
    final = {"discovery": phases}
    if logs:
        calls.append(journal.install(journal.LIFETIME))
        labels = [journal.OPEN, journal.CHANGE, journal.JOIN, journal.CHANGE, journal.LEAVE, journal.CHANGE,
                  journal.CLOSE]
        final["logs"] = [journal.entry(label, events.ID) for label in labels]
    calls.extend([events.control("pop", LIFETIME, wait, waitFor="topology", count=2),
                  events.control("push", events.CLOSE)])
    destroy = events.control("destroy", events.CLOSE, final)
    if logs:
        # Bind the opening callback's id before checking any log references.
        ordered = {k: v for k, v in destroy.expect.fields.items() if k != "logs"}
        ordered["logs"] = final["logs"]
        destroy = replace(destroy, expect=replace(destroy.expect, fields=ordered))
    extra = (LIFETIME, journal.LIFETIME) if logs else (LIFETIME,)
    calls.append(replace(destroy, rules=(*destroy.rules, *extra)))
    cls = journal.Journal if logs else events.Lifecycle
    return cls("driver-balanced-" + ("journal" if logs else "lifecycle"), tuple(calls), PROFILE)


def selection():
    wait = select.local("pop", CHOOSE, {"descriptions": [{"type": ROLE}]}, waitFor="server", count=1)
    insert, = select.insert("c_selection_load_balanced", INSERT)
    insert = replace(insert, rules=(*insert.rules, CHOOSE))
    return select.Selection("driver-balanced-selection", (*select.open_pool(), wait, insert, *select.close_pool()),
                            PROFILE, application=None)


def service():
    # The client logs the insert and the rejected find. The explicit
    # greeting and the final readback are outside the logging window.
    plan = log.published({"suite": log.SERVICE, "testIndex": 0, "documents": [], "operations": [INSERT, FAIL]})
    calls = []
    bound = False
    for call in plan.steps:
        fields = call.expect.fields
        if "callbacks" not in fields:
            calls.append(call)
            continue
        for event in fields["callbacks"]:
            key = "mongoc_apm_command_" + event["phase"] + "_get_service_id"
            require(key in event["calls"], "C service identity accessor")
            event["calls"][key] = SERVICE if bound else Bind(SERVICE.name, SERVICE.kind)
            bound = True
        for entry in fields.get("logs", []):
            value = entry["calls"][log.DATA]
            entry["calls"][log.DATA] = replace(value, fields={**value.fields, "serviceId": HexObjectId(SERVICE)},
                                               absent=tuple(k for k in value.absent if k != "serviceId"))
        rules = tuple(r for r in call.rules if r not in ("client.apm_connection", log.OBSERVE))
        calls.append(replace(call, rules=(*rules, CORRELATE)))
    return replace(plan, name="driver-balanced-log-service", profile=PROFILE, steps=tuple(calls))


def published():
    return [lifecycle(), lifecycle(logs=True), service(), selection()]


def histories():
    return [*published(), *balanced_cursors.histories(), *balanced_cursor_faults.histories()]
