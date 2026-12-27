"""Admission checks on the single private config shard with no migrations."""

from dataclasses import replace

from . import api_strict_fields as api, operator_trials, replica, routing
from .histories import read_all
from .model import Model
from .terms import History, Step, same_pattern


SUITE = "monitored-router"
PREFIX = "monitor_router_"
SCOPE = "client.router_scope"
STRICT = "client.router_strict"
TRIALS = ("abortMoveCollection", "abortUnshardCollection", "commitReshardCollection", "abortReshardCollection",
          "transitionFromDedicatedConfigServer", "transitionToDedicatedConfigServer", "removeShard")
CLEAN = "cleanupOrphaned"


def request(command, ns):
    if command == "removeShard":
        return {command: "missing"}
    if command.startswith("transition"):
        return {command: 1}
    return {command: ns}


def checks(*, strict):
    label = PREFIX + ("strict" if strict else "scope")
    db = "route_" + label
    m = Model(label, "items", db)
    m.issue({"insert": m.collection, "documents": [{"_id": 1}, {"_id": 2}]})
    ns = db + "." + m.collection
    if not strict:
        m.steps.append(routing.listing())
    for command in (TRIALS if strict else (*TRIALS, CLEAN)):
        # Probe admission before an operation can reach any in-flight migration.
        # Only the absent shard and the member-only cleanup use admin on the
        # unversioned client. The other calls target the application database.
        database = "admin" if strict or command in ("removeShard", CLEAN) else db
        body = request(command, ns)
        failure = operator_trials.failure(api.ERROR if strict else None)
        if strict:
            failure = replace(failure, fields={**failure.fields, "codeName": "APIStrictError"})
        m.steps.append(Step(routing.WIRE, {**body, "$db": database}, failure))
        if not strict:
            m.steps.append(routing.listing())
        read_all(m)
    h = History(label, tuple(m.steps), replica.ROUTER)
    if strict:
        steps = tuple(replace(s, request={**s.request, "apiVersion": "1", "apiStrict": True}) for s in h.steps)
        return api.monitored(replace(h, steps=steps), STRICT)
    return api.configured(h, SCOPE, None)


def histories():
    for mode in (False, True):
        yield checks(strict=mode)


def registered(plan):
    return any(same_pattern(plan, p) for p in histories() if p.name == plan.name)
