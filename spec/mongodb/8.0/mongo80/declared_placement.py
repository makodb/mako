"""Raw router checks for namespace, collection identity and initial chunk fields."""

from dataclasses import replace

from . import command_aliases, placement, redistribution, refinement, shard_fields as keys
from .declared_catalog import rejected
from .histories import read_all
from .routing import WIRE, admin
from .terms import Step, ok


SUITE = "declaration-placement"
PREFIX = "typed_placement_"
SHARD = "shardCollection"
ALIAS = "shardcollection"
UUID = "collectionUUID"
INITIAL = "numInitialChunks"


def unchanged(p):
    if p.key is None:
        keys.list_id(p, p.c, keys.CURRENT)
        p.indexes()
        redistribution.ordinary(p)
    else:
        keys.inspect(p)
        p.indexes()
        p.distribution()
        read_all(p.m)


def identity(command):
    label = PREFIX + command
    if command == SHARD:
        p = placement.Placement(label)
        p.index()
        p.insert((1, 2), (2, 5))
        key = placement.RANGE
    else:
        p = refinement.Refinement(label)
        key = refinement.EXTENDED
        p.build("candidate", key)
    keys.identify(p)
    control = admin("keys.match", {command: p.ns, "key": key, UUID: keys.CURRENT}, ok())
    p.m.steps.append(rejected(control, UUID, "declaration.placement_uuid"))
    unchanged(p)
    p.m.steps.append(control)
    p.key = key
    keys.inspect(p)
    return replace(refinement.finish(p), name=label)


def initial():
    p = placement.Placement(PREFIX + INITIAL)
    keys.identify(p)
    body = {SHARD: p.ns, "key": placement.HASH, INITIAL: 4}
    control = admin("keys.removed", body, ok())
    p.m.steps.append(rejected(control, INITIAL, "declaration.initial_type"))
    unchanged(p)
    p.shard(placement.HASH)
    valid = p.m.steps[-1]
    p.m.steps[-1] = replace(valid, rules=(*valid.rules, "keys.removed"), request=control.request)
    keys.inspect(p)
    request = {"find": "chunks", "filter": {"uuid": keys.CURRENT},
               "projection": {"_id": 0, "shard": 1}, "$db": "config"}
    rows = [{"shard": placement.SHARD}]
    p.m.steps.append(Step((*WIRE, "keys.removed"), request, placement.cursor(rows, "config.chunks")))
    p.insert((1, 4), (2, 5))
    return replace(refinement.finish(p), name=PREFIX + INITIAL)


def alias():
    p = placement.Placement(PREFIX + "alias")
    p.index()
    keys.identify(p)
    body = {SHARD: p.ns, "key": placement.RANGE}
    p.m.steps.append(rejected(admin("keys.match", body, ok()), SHARD, "declaration.alias_namespace"))
    unchanged(p)
    p.shard()
    keys.inspect(p)
    p.insert((1, 4), (2, 8))
    plan = command_aliases.use(refinement.finish(p), PREFIX + "namespace", ALIAS)
    steps = tuple(replace(s, invalid_type=SHARD) if "declaration.alias_namespace" in s.rules else s
                  for s in plan.steps)
    return replace(plan, steps=steps)


def histories():
    yield identity(SHARD)
    yield identity(keys.REFINE)
    yield initial()
    yield alias()
