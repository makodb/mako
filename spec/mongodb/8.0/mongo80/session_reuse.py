"""Session pool order on a single client and on a checked-out client."""

from dataclasses import replace

from . import pool_settings, stable_client
from .client import Call, ClientHistory, ComparedCall
from .terms import Bind, Contains, DifferentFrom, Kind, Ref, ok

SUITE = "session-reuse"
USED = "client.session_pool_used"
UNUSED = "client.session_pool_unused"
DISCARD = "client.session_pool_discard"
PREFIX = "driver-session_order_"


def request(name, api, rule, **values):
    cmd = {"api": "mongoc_client_" + api, "poolOrder": True, **values}
    if name in ("B", "D"):
        cmd["alternateSession"] = True
    return Call((rule,), None, cmd, Contains({"success": True, "events": []}, ("error",)))


def identifier(name, used, rule):
    call = request(name, "session_get_lsid", rule)
    index = "ABCD".index(name)
    ident = Ref("pool" + name, Kind.UUID4)
    if index < 2:
        pattern = Kind.UUID4 if not index else DifferentFrom(Ref("poolA", Kind.UUID4))
        match = Bind(ident.name, pattern)
    else:
        match = Ref("poolB" if name == "C" else "poolA")
    prior = list("ABCD"[:index])
    reuse = "B" if name == "C" else "A" if name == "D" else None
    fields = {**call.expect.fields, "lsid": {"id": match}, "matches": {key: key == reuse for key in prior}}
    call = replace(call, expect=Contains(fields, ("error",)))
    if not used and index >= 2:
        # Equality to each previously copied BSON id is observable again
        # at the getter. This comparison needs no earlier successful step.
        other = {**fields, "lsid": {"id": Kind.UUID4}, "matches": {key: False for key in prior}}
        call = ComparedCall.alongside(call, DISCARD, Contains(other, ("error",)))
    return call


def ping(name, pooled):
    body = {"ping": 1}
    cmd = request(name, "command_with_opts", USED, useSession=True, database="admin", command=body)
    event = {"name": "ping", "database": "admin",
             "command": Contains({"ping": 1, "lsid": {"id": Ref("pool" + name)}},
                                 ("txnNumber", "autocommit", "startTransaction"))}
    if pooled:
        event["operationId"] = Kind.INT64
    return stable_client.annotate(replace(cmd, rules=(USED, "client.monitor"), command="ping",
                                  expect=Contains({"success": True, "events": [event], "reply": ok()},
                                                  ("error",))), None)


def history(used, pooled):
    name = PREFIX + ("used" if used else "unused") + ("_pool" if pooled else "_direct")
    rule = USED if used else UNUSED
    stages = []
    for names in ("AB", "CD"):
        for handle in names:
            stages.extend((request(handle, "start_session", rule), identifier(handle, used, rule)))
            if used and names == "AB":
                stages.append(ping(handle, pooled))
        stages.extend(request(handle, "session_destroy", rule) for handle in names)
    if not pooled:
        return ClientHistory(name, tuple(stages), profile="replica")
    pool = pool_settings.Pool()
    pool.maximum(1)
    pool.take(1)
    pool.steps.extend(stages)
    pool.release(1)
    return replace(pool.finish("sessions"), name=name, profile="replica")


def histories():
    for used in (True, False):
        for pooled in (False, True):
            yield history(used, pooled)


def independent(plan, index):
    from .terms import same_pattern
    return (type(index) is int and 1 <= index <= len(plan.steps)
            and type(plan.steps[index - 1]) is ComparedCall
            and plan.steps[index - 1].review.rule == DISCARD
            and any(same_pattern(plan, history(False, pooled)) for pooled in (False, True)))
