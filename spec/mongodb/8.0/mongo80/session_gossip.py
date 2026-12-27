"""Session prose 3. A fresh client sends the previous reply's whole clock."""

from dataclasses import replace

from . import replica, stable_client
from .causal import cluster
from .client import Call, Client, event
from .terms import Bind, Contains, Kind, Ref, TimeFloor, ok, require


SUITE = "session-gossip"
RULE = "client.session_gossip"
METHODS = ("ping", "aggregate", "find", "insert")
PROFILES = ("replica", replica.ROUTER)
PREFIX = "driver-gossip_"
RECEIVED = Ref("firstReply")


def repeat(method, profile):
    require(method in METHODS and profile in PROFILES, "cluster time pair")
    c = Client("gossip_" + profile + "_" + method)
    for index in (1, 2):
        if method == "ping":
            command = {"ping": 1}
            started = {**event(command), "database": "admin"}
            request = {"api": "mongoc_client_command_simple", "database": "admin", "command": command}
            result = Contains({"success": True, "events": [started], "reply": ok()}, ("error",))
            c.calls.append(Call(("client.monitor",), method, request, result))
        elif method == "aggregate":
            c.aggregate([])
        elif method == "find":
            c.find({})
        else:
            c.insert([{"_id": index}])
        step = c.calls.pop()
        start, = step.expect.fields["events"]
        sent = cluster(Kind.LOGICAL_TIME) if index == 1 else RECEIVED
        body = start["command"]
        started = {**start, "command": replace(body, fields={**body.fields, "$clusterTime": sent})}
        if index == 1:
            received = Bind(RECEIVED.name, cluster(Bind("firstTime", Kind.LOGICAL_TIME)))
        else:
            received = cluster(TimeFloor(Ref("firstTime")))
        reply = Contains({"$clusterTime": received})
        expect = replace(step.expect, fields={**step.expect.fields, "events": [started], "clocks": [reply]})
        c.calls.append(replace(step, rules=(*step.rules, RULE), expect=expect,
                               request={**step.request, "observeTimes": True}))
    plan, = stable_client.ordinary([replace(c.finish(), profile=profile)])
    return plan


def histories():
    for profile in PROFILES:
        for method in METHODS:
            yield repeat(method, profile)
