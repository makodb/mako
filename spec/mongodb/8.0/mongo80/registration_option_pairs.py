"""Shard registration, database primary, zone, key and interval controls."""

from dataclasses import replace

from . import owners, placement, range_cases, range_option_pairs, ranges, refinement, replica, routing, shard_fields
from .model import Model
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .terms import Bind, History, Kind, LaterTime, Number, Ref, Step, ok, require


SUITE = "registration-option-types"
SCOPE = {"addShard": "name", "enableSharding": "primaryShard", "removeShardFromZone": "zone",
         "refineCollectionShardKey": "key", "mergeChunks": "bounds"}
REGISTER = "registration_type_register"


def bad(control):
    if control.command == "mergeChunks":
        return range_option_pairs.selector_failure(control, "bounds")
    return rejection(routing.WIRE, control.request, SCOPE[control.command], "option.registration_type")


def roster(*, initial=False):
    base = Ref("configTopology", Kind.LOGICAL_TIME)
    other = Ref("shardTopology")
    config = Bind(base.name, base.kind) if initial else base
    east = Bind(other.name, LaterTime(base)) if initial else other
    entries = [{"_id": routing.SHARD, "host": routing.CONFIG, "topologyTime": config},
               {"_id": owners.SHARD, "host": owners.ADDRESS, "topologyTime": east}]
    body = {"find": "shards", "projection": {"_id": 1, "host": 1, "topologyTime": 1},
            "sort": {"_id": 1}, "$db": "config"}
    return Step((*routing.WIRE, "option.roster"), body, placement.cursor(entries, "config.shards"))


def register():
    # The two-shard bootstrap has already registered this private replica set.
    cmd = {"addShard": owners.ADDRESS, "name": owners.SHARD}
    control = routing.admin("option.repeat_shard", cmd, ok())
    reserved = routing.admin("option.reserved_shard", {**cmd, "name": routing.SHARD}, failure(None))
    steps = [owners.listing(), roster(initial=True)]
    for attempt in (bad(control), reserved, control, control):
        steps.extend((attempt, owners.listing(), roster()))
    return History(REGISTER, tuple(steps), replica.SHARDS)


def primary(label):
    m = Model(label, "items", "route_" + label)
    current, control = owners.assignment(m.database, routing.SHARD)
    m.steps.append(control)
    owners.route(m, {"insert": m.collection, "documents": owners.items("original")})
    _, conflict = owners.assignment(m.database, owners.SHARD, current)
    for request in (bad(control), replace(conflict, expect=failure(None)), control):
        m.steps.extend((request, owners.primary_row(m.database, current)))
        owners.route(m, {"find": m.collection, "sort": {"_id": 1}})
        m.steps.extend(owners.resident(m, current))
    return History(m.name, m.finish().steps, replica.SHARDS)


def zone(label):
    p = ranges.Zones(label)
    p.add("East")
    p.add("West")
    before = p.m.steps[-1]
    p.remove("West")
    p.m.steps[-2:-2] = [bad(p.m.steps[-2]), before]
    p.remove("East")
    return range_cases.finish(p)


def key(label):
    p = refinement.Refinement(label)
    p.build("forward", refinement.EXTENDED)
    backward = {"v": 1, "code": 1}
    p.build("backward", backward)
    shard_fields.identify(p)
    shard_fields.inspect(p)
    before = p.m.steps[-2:]
    p.refine(backward)
    wrong = p.m.steps.pop()
    require("refine.prefix" in wrong.rules, "independent prefix test")
    p.refine(refinement.EXTENDED)
    control = p.m.steps.pop()
    p.m.steps.extend([bad(control), *before, replace(wrong, expect=failure(None)), *before, control])
    shard_fields.inspect(p)
    return refinement.finish(p)


def merge(label):
    p = ranges.Chunks(label)
    shard_fields.identify(p)
    p.insert((1, 0), (2, 10), (3, 20))
    for cut in (0, 10, 20):
        p.split(cut)
    before = range_option_pairs.partition(0, 10, 20)
    after = range_option_pairs.partition(0, 20)
    p.merge(1, 20)
    wrong = p.m.steps.pop()
    p.merge(0, 20)
    control = p.m.steps.pop()
    p.m.steps.extend((before, bad(control), before, replace(wrong, expect=failure(None)), before, control, after))
    return range_cases.finish(p)


def independent(plan, index):
    step = plan.steps[index - 1]
    if not step.request or step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def paired(*, driver):
    label = ("c_" if driver else "w_") + "registration_type_primary"
    for plan in (register(), replace(primary(label), name="registration_type_primary")):
        if driver:
            steps = tuple(s for s in plan.steps if not s.on_member and type(s) is not owners.DataStep)
            plan = monitored(replace(plan, steps=steps), "client.registration_option")
        yield plan


def histories(*, driver):
    yield from paired(driver=driver)
    for factory in (zone, key, merge):
        name = "registration_type_" + factory.__name__
        plan = replace(factory(("c_" if driver else "w_") + name), name=name)
        if driver:
            plan = range_option_pairs.client(plan, "client.registration_option")
        yield plan
