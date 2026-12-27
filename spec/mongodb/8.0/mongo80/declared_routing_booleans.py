"""Optional Boolean parser examples on sharding DDL and migrations."""

from dataclasses import replace

from . import declared_booleans as flags, declared_placement, interval_moves, move_option_pairs as moves
from . import owners, partition_moves, placement, refinement, routing, shard_fields as keys
from .option_pairs import monitored
from .terms import Step, ok, require


SUITE = "declaration-boolean-routing"
PREFIX = "typed_route_bool_"
ENFORCE = "enforceUniquenessCheck"
IMPLICIT = "implicitlyCreateIndex"
KEY = "declaration.optional_key"
MOVE = "declaration.optional_move"


def sharding(*, driver):
    name = PREFIX + "keys"
    p = placement.Placement(name + ("_c" if driver else "_w"))
    p.index()
    p.insert((1, 4), (2, 5))
    candidate = {"key": refinement.EXTENDED, "name": "candidate"}
    p.m.state.catalog.indexes["candidate"] = candidate
    add = {"createIndexes": p.c, "indexes": [candidate], "$db": p.db}
    p.m.steps.append(Step((*routing.WIRE, "keys.unique"), add, ok(numIndexesBefore=2, numIndexesAfter=3)))
    keys.identify(p)
    for verb, key, options in (("shardCollection", placement.RANGE, {IMPLICIT: False, "unique": True}),
                               (keys.REFINE, refinement.EXTENDED, {})):
        cmd = {verb: p.ns, "key": key, ENFORCE: False, **options}
        control = routing.admin("keys.unique", cmd, ok())
        for field in (ENFORCE, IMPLICIT):
            if field in cmd:
                for bad in flags.errors(control, field, rule=KEY):
                    p.m.steps.append(bad)
                    declared_placement.unchanged(p)
        p.m.steps.append(control)
        p.key = key
        keys.inspect(p, True)
    plan = replace(refinement.finish(p), name=name)
    return monitored(plan, "client.optional_key") if driver else plan


def transfer(kind, *, driver):
    name = PREFIX + kind
    t = partition_moves.Transfer("right", name=name + ("_c" if driver else "_w"), distribute=False)
    moves.layout(t)
    moves.merged(t)
    point = {"_id": 0}
    if kind == "range":
        cmd = {"moveRange": t.ns, "min": point, "max": {"_id": 20}, "toShard": owners.SHARD,
               "waitForDelete": True}
        paths = ("secondaryThrottle",)
    else:
        cmd = {"moveChunk": t.ns, "find": point, "to": owners.SHARD}
        prefix = "" if kind == "aliases" else "_"
        paths = (prefix + "secondaryThrottle", prefix + "waitForDelete")
    cmd.update(dict.fromkeys(paths, True), forceJumbo=False, writeConcern={"w": 1})
    control = routing.admin("option.move_accept", cmd, ok())
    for path in paths:
        for bad in flags.errors(control, path, manual=kind != "aliases", rule=MOVE):
            t.m.steps.append(bad)
            moves.layout(t)
    moves.merged(t)
    t.m.steps.append(control)
    if kind == "range":
        interval_moves.selection(t.map, 0, 20)
    else:
        request, accepted = t.map.move(owners.SHARD, point=0)
        require(accepted and request == {"find": point}, "same bounded chunk")
    return moves.arrival(t, name, 0, 20, driver=driver)


def paired(*, driver):
    for kind in ("aliases", "underscored", "range"):
        yield transfer(kind, driver=driver)


def independent(plan, index):
    if plan.name.endswith("_keys"):
        step = plan.steps[index - 1]
        if step.command not in ("shardCollection", keys.REFINE):
            return False
        return KEY in step.rules or step.expect.fields.get("success") is False
    return moves.independent(plan, index)


def histories(*, driver):
    yield sharding(driver=driver)
    yield from paired(driver=driver)
