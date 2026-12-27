"""Stable API declarations and independently observed primary-shard moves."""

from dataclasses import replace

from . import operator_trials, owners, replica, routing, stable, stable_client
from .client import Call, ClientHistory, ComparedCall, simple_commands
from .terms import Contains, ok, require, same_pattern

PREFIX = "driver-api_primary_"
OBSERVER = "client.primary_observer"
CATALOG = "client.primary_catalog"
READ = "client.primary_read"
ENABLE = "client.primary_enable"
MOVE = "client.primary_move"


def ordinary(rule, step):
    call, = simple_commands("primary", rule, [step]).steps
    return stable_client.annotate(replace(call, request={**call.request, "clientSlot": 1}), None)


def application(rule, step, config):
    req, started = operator_trials.simple_command(step, replica.SHARDS)
    accepted = Contains({"events": [started], "success": True, "reply": step.expect}, ("error",))
    call = Call(("client.monitor", rule), step.command, req, accepted)
    if config.get("strict"):
        code = stable.ERRORS["api.strict"][0]
        error = stable.error("api.strict")
        error = Contains({**error.fields, "code": code}, ("writeErrors", "writeConcernError"))
        call = replace(call, expect=operator_trials.server_failure(error, started))
        if rule == MOVE:
            # Preserve the public exclusion. Separately ask whether a
            # completed move satisfies the ordinary reply contract.
            call = ComparedCall.alongside(call, "client.primary_execution", accepted)
    return stable_client.annotate(call, config)


def program(label, options):
    config = {"version": "1", **options}
    db = "route_primary_" + label
    _, selection = owners.assignment(db, routing.SHARD)
    previous = owners.primary_row(db, routing.SHARD)
    move = owners.change(db, owners.SHARD)
    final = owners.primary_row(db, owners.SHARD)
    observer = Call((OBSERVER,), None, {"api": "mongoc_client_new", "clientSlot": 1},
                    Contains({"events": [], "success": True}, ("error",)))
    versions = Contains({"apiVersions": [], "deprecatedApiVersions": []})
    names = {"movePrimary": versions, "enableSharding": versions}
    metadata = routing.admin("api.advertisement", {"listCommands": 1}, ok(commands=Contains(names)))
    old, new = ordinary(READ, previous), ordinary(READ, final)
    observed = ComparedCall.alongside(old, "client.primary_moved", new.expect) if config.get("strict") else new
    steps = (stable_client.configure(config), observer, ordinary(CATALOG, metadata),
             ordinary("client.owners_assign", selection), application(ENABLE, selection, config), old,
             application(MOVE, move, config), observed, ordinary("client.owners_primary", move), new)
    # No request, including either readback, depends on a prior answer.
    require(steps[6].request["command"] == steps[8].request["command"], "identical move bodies")
    return ClientHistory(PREFIX + label, steps, replica.SHARDS)


def histories():
    for name, options in (("version", {}), ("explicit", {"strict": False}),
                          ("strict", {"strict": True}), ("both", {"strict": True, "deprecationErrors": True})):
        yield program(name, options)


def registered(plan):
    return any(p.name == plan.name and same_pattern(p, plan) for p in histories())


def independent(plan, index):
    # The next read uses a fixed filter. Moving again to the same
    # destination is safe from either assignment in this empty database.
    return index in (7, 8) and registered(plan)
