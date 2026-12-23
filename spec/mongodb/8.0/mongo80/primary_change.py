"""Client discovery across unforced stepdown on three isolated voters."""

from dataclasses import dataclass, replace

from . import monitor_recovery, replica
from .client import Call, Client, ClientHistory
from .terms import Bind, Contains, DifferentFrom, Kind, Ref, ok, require
from .topology_events import ROOT, control


SUITE = ROOT + "rediscover-quickly-after-step-down"
APP = "replSetStepDownTest"
DATABASE = monitor_recovery.DATABASE
TYPE = "ReplicaSetWithPrimary"
OBSERVE = "client.primary_change"
WRITE = "client.primary_write"
UNFREEZE = "client.primary_release"
PUBLISHED = "client.primary_equal"
MANUAL = "client.primary_longer"


@dataclass(frozen=True)
class Election(ClientHistory):
    application: str = APP
    heartbeat_ms: int = 60000
    selection_ms: int = 5000


def batch(c, first, server):
    c.insert([{"_id": first}, {"_id": first + 1}], many=True)
    step = monitor_recovery.pooled(c, WRITE)
    fields = step.expect.fields
    event, = fields["events"]
    command = event["command"]
    concern = {"writeConcern": Contains({"w": "majority"})}
    monitored = replace(command, fields={**command.fields, **concern})
    row = {**event, "command": monitored, "serverId": server}
    return replace(step, expect=replace(step.expect, fields={**fields, "events": [row]}))


def admin(command, rule, *, secondary=False):
    request = {"api": "mongoc_client_command_simple", "command": command, "database": "admin",
               "electionControl": True, "secondary": secondary}
    expected = Contains({"success": True, "reply": ok(), "logs": [], "events": []}, ("error",))
    return Call((rule,), next(iter(command)), request, expected)


def history(seconds):
    # Keep the manual's strictly longer interval separate from the C fixture.
    # The 8.0.38 majority tests explicitly exercise equal periods.
    require(type(seconds) is int and seconds in (30, 31), "reviewed election interval")
    c = Client("rediscovery_" + str(seconds))
    old = Ref("firstPrimary", Kind.INT64)
    new = Ref("electedPrimary")
    before = {"primary": {"type": TYPE, "id": old}}
    after = {"primary": {"type": TYPE, "id": Bind(new.name, DifferentFrom(old))}}
    release = admin({"replSetFreeze": 0}, UNFREEZE, secondary=True)
    step_down = admin({"replSetStepDown": seconds, "secondaryCatchUpPeriodSecs": 30, "force": False},
                      PUBLISHED if seconds == 30 else MANUAL)
    calls = (monitor_recovery.prepare(c, [{"_id": 1}, {"_id": 2}]),
             control("new_with_error", OBSERVE), control("set_error_api", OBSERVE),
             control("set_apm_callbacks", OBSERVE, observeElection=True),
             control("pop", OBSERVE, waitFor="primary", count=1),
             batch(c, 3, Bind(old.name, old.kind)),
             control("push", OBSERVE, before, recordPrimary=True), release, step_down,
             control("pop", OBSERVE, after, waitFor="primaryChange", count=1, timeoutMS=15000),
             batch(c, 5, new), control("push", OBSERVE), control("destroy", OBSERVE),
             monitor_recovery.readback(c))
    return Election("driver-" + c.name, calls, profile=replica.VOTERS, retry_reads=True, retry_writes=True)


def histories():
    return [history(seconds) for seconds in (31, 30)]
