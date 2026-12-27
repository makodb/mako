"""Session prose 20 across foreground and background server monitoring."""

from dataclasses import replace

from . import heartbeat_modes, stable_client, topology_events
from .causal import cluster
from .client import Call, Client, ClientHistory, ComparedCall
from .terms import Bind, Contains, Kind, LaterTime, Ref, TimeFloor, ok, require, same_pattern


SUITE = "session-heartbeats"
PREFIX = "driver-session_heartbeat_"
RULE = "client.session_heartbeat"
ADVANCE = "client.session_heartbeat_write"
POLL = "client.session_heartbeat_poll"
SNAPSHOT = "client.session_pool_clock"
PUBLIC = "client.session_pool_gossip"
INTERVAL = 500
FIRST = Ref("firstTime")
WRITE = Ref("writeTime")


def ping(pooled, first):
    request = {"api": "mongoc_client_command_simple", "database": "admin", "command": {"ping": 1}}
    cmd = Contains({"ping": 1, "$clusterTime": cluster(Kind.LOGICAL_TIME) if first else Ref("firstClock")})
    started = {"name": "ping", "database": "admin", "command": cmd}
    fields = {"events": [started], "success": True}
    if pooled:
        started["operationId"] = Kind.INT64
        fields["logs"] = []
    if first:
        clock = Bind("firstClock", cluster(Bind(FIRST.name, Kind.LOGICAL_TIME)))
    else:
        clock = cluster(TimeFloor(WRITE))
        fields["heartbeat"] = {"sentClusterTime": False, "reply": ok(**{"$clusterTime": cluster(TimeFloor(WRITE))})}
    fields["reply"] = ok(**{"$clusterTime": clock})
    ordinary = Call(("client.monitor", RULE), "ping", request, Contains(fields, ("error",)))
    if first and pooled:
        # Pooled stream acquisition retains the topology from before the handshake.
        event = {**started, "command": Contains({"ping": 1}, ("$clusterTime",))}
        release = replace(ordinary, rules=(*ordinary.rules, SNAPSHOT),
                          expect=Contains({**fields, "events": [event]}, ("error",)))
        public = {**fields, "reply": ok(**{"$clusterTime": cluster(Kind.LOGICAL_TIME)})}
        return ComparedCall.alongside(release, PUBLIC, Contains(public, ("error",)))
    return ordinary


def advance(name):
    # A second C client must obtain a later clock on this same primary.
    c = Client(name)
    c.insert([{"_id": 1, "advance": "$clusterTime"}])
    step, = c.calls
    reply = Contains({"$clusterTime": cluster(Bind(WRITE.name, LaterTime(FIRST)))})
    expect = replace(step.expect, fields={**step.expect.fields, "clocks": [reply]})
    return replace(step, request={**step.request, "observeTimes": True}, expect=expect,
                   rules=(*step.rules, ADVANCE))


def history(pooled):
    require(type(pooled) is bool, "foreground or pooled monitor")
    suffix = "pool" if pooled else "direct"
    commands = [ping(pooled, True), advance("heartbeat_" + suffix), ping(pooled, False)]
    if pooled:
        control = topology_events.control
        prefix = [{heartbeat_modes.START: False}, {heartbeat_modes.SUCCESS: False}] * 2
        commands = [control("new_with_error", POLL), control("set_error_api", POLL),
                    control("set_apm_callbacks", POLL, observeHeartbeats=True), control("pop", POLL, deferWait=True),
                    *commands, control("push", POLL, {"discovery": prefix}, waitFor="succeeded", count=2, prefix=4),
                    control("destroy", POLL)]
    plan = ClientHistory(PREFIX + suffix, tuple(commands), "replica")
    return next(stable_client.ordinary([plan]))


def histories():
    return [history(False), history(True)]


def pooled(plan):
    for pool in (False, True):
        if same_pattern(plan, history(pool)):
            return pool
    raise ValueError("invalid heartbeat clock schedule")
