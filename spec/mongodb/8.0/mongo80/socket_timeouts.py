"""Observable client socket timeouts on an unchanged standalone topology."""

from dataclasses import dataclass, replace

from . import pool_settings
from .client import Call, ClientHistory
from .terms import Bind, Contains, ElapsedMillis, Kind, Long, Ref, ok, require


SUITE = "socket-timeouts"
OVERRIDE = "client.socket_override"
RESTORE = "client.socket_restore"
WAIT = "client.socket_wait"
TIMEOUT = "client.socket_expire"
SETTER = "mongoc_client_set_sockettimeoutms"
SHORT, LONG, AWAIT = 100, 3000, 700
VERSION = {"processId": Ref("helloProcess", Kind.OBJECT_ID), "counter": Ref("helloCounter", Kind.COUNTER)}


@dataclass(frozen=True)
class Program(ClientHistory):
    pooled: bool = False


def setting(pooled, ms):
    require(type(ms) is int and ms in (SHORT, LONG), "bounded socket override")
    fields = {"success": True, "events": []}
    if pooled:
        fields["logs"] = []
    return Call((OVERRIDE,), None, {"api": SETTER, "socketMS": ms}, Contains(fields, ("error",)))


def hello(pooled, *, first=False, timeout=False):
    require(not first or not timeout, "bind before a timed read")
    command = {"hello": 1}
    if not first:
        command["maxAwaitTimeMS"] = Long(AWAIT)
    req = {"api": "mongoc_client_command_simple", "database": "admin",
           "command": command, "socketProbe": "bind" if first else "await"}
    sent = (Contains(command, ("topologyVersion", "maxAwaitTimeMS")) if first else
            Contains({**command, "topologyVersion": Contains(VERSION)}))
    event = {"name": "hello", "database": "admin", "command": sent}
    fields = {"success": not timeout, "events": [event]}
    if pooled:
        event["operationId"] = Kind.INT64
        fields["logs"] = []
    if timeout:
        fields["error"] = Contains({"streamSocket": True, "message": Kind.NONEMPTY})
        fields["elapsedMS"] = ElapsedMillis(SHORT - 10)
    else:
        version = {k: Bind(v.name, v.kind) for k, v in VERSION.items()} if first else VERSION
        fields["reply"] = ok(isWritablePrimary=True, topologyVersion=Contains(version))
        if not first:
            fields["elapsedMS"] = ElapsedMillis(AWAIT - 10)
    return Call(("client.monitor", TIMEOUT if timeout else WAIT), "hello", req,
                Contains(fields, ("reply",) if timeout else ("error",)))


def program(pooled, expire):
    require(type(pooled) is type(expire) is bool, "one private socket timeout program")
    label = ("pool" if pooled else "single") + ("_expired" if expire else "_unused")
    p = pool_settings.Pool() if pooled else None
    if p:
        p.maximum(1)
        p.take(1)
    steps = p.steps if p else []
    steps.extend((hello(pooled, first=True), setting(pooled, SHORT)))
    if expire:
        steps.append(hello(pooled, timeout=True))
    if p:
        p.release(1)
        p.take(1)
        take = steps[-1]
        fields = {**take.expect.fields, "sameClient": True}
        steps[-1] = replace(take, rules=(*take.rules, RESTORE), request={**take.request, "checkReturn": True},
                            expect=replace(take.expect, fields=fields))
    else:
        steps.append(setting(False, LONG))
    steps.append(hello(pooled))
    if p:
        p.release(1)
        steps = p.finish(label).steps
    return Program("driver-socket_" + label, tuple(steps), pooled=pooled)


def histories():
    return [program(pool, expire) for pool in (False, True) for expire in (False, True)]
