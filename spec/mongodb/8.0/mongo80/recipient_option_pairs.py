"""Registered and rejected explicit recipients with two private shards."""

from dataclasses import replace

from . import collection_move, move_option_pairs as chunk, owners, partition_moves, partitions
from . import placement, redistribution, replica, routing
from .model import Model
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .range_option_pairs import join_chunks
from .terms import Bind, History, Kind, Number, Ref, Step, WallDelay, ok


SUITE = "recipient-option-types"
SCOPE = {"moveCollection": ("toShard",), "unshardCollection": ("toShard",)}
CLIENT = "client.recipient_option"


def rejected(control):
    yield rejection(routing.WIRE, control.request, "toShard", "option.recipient_type")
    unknown = {**control.request, "toShard": "unregistered"}
    yield Step((*routing.WIRE, "reshape.recipient"), unknown, failure(None))
    if control.command == "moveCollection":
        absent = {k: v for k, v in control.request.items() if k != "toShard"}
        yield Step((*routing.WIRE, "option.recipient_required"), absent, failure(None))


def completion(control):
    rule = "transfer.clock" if control.command == "moveCollection" else "reshape.single_clock"
    before = Bind("beforeRecipient", Kind.WALL_TIME)
    after = WallDelay(Ref(before.name, before.kind), redistribution.FIVE_MINUTES_MS)
    yield routing.admin(rule, {"hello": 1}, ok(msg="isdbgrid", localTime=before))
    yield control
    yield routing.admin(rule, {"hello": 1}, ok(msg="isdbgrid", localTime=after))


def move(label):
    db = "route_" + label
    primary, choose = owners.assignment(db, routing.SHARD)
    m = Model(label, "items", db)
    ns = db + "." + m.collection
    m.steps.extend((choose, redistribution.toggle(False)))
    other = Model(label, "unchanged", db)
    for model in (m, other):
        collection_move.mutation(model, {"insert": model.collection, "documents": owners.items(model.collection)})
        collection_move.inspect(model, primary)
    m.steps.extend(other.steps)
    other.steps.clear()
    cmd = {"moveCollection": ns, "toShard": owners.SHARD}
    control = routing.admin("transfer.submit", cmd, ok())
    for bad in rejected(control):
        m.steps.append(bad)
        collection_move.inspect(m, primary)
        m.steps.append(owners.primary_row(db, primary))
    m.steps.extend(completion(control))
    m.steps.extend((collection_move.metadata(ns), owners.primary_row(db, primary)))
    collection_move.inspect(m, owners.SHARD)
    collection_move.mutation(m, {"insert": m.collection, "documents": [{"_id": 8, "v": 80}]})
    collection_move.inspect(m, owners.SHARD)
    collection_move.inspect(other, primary)
    m.steps.extend(other.finish().steps)
    return m, ns


def unshard(label):
    t = partition_moves.Transfer("right", name=label, distribute=False)
    m = t.m
    selector, _ = t.map.move(owners.SHARD, bounds=(0, 20))
    body = {"moveChunk": t.ns, "to": owners.SHARD, **selector, "_waitForDelete": True}
    m.steps.append(routing.admin("partition.move", body, ok()))
    chunk.layout(t)
    chunk.merged(t)
    cmd = {"unshardCollection": t.ns, "toShard": owners.SHARD}
    control = routing.admin("reshape.single", cmd, ok())
    for bad in rejected(control):
        m.steps.append(bad)
        chunk.layout(t)
        chunk.merged(t)
    m.steps.extend(completion(control))
    stages = [{"$shardedDataDistribution": {}}, {"$match": {"ns": t.ns}}]
    m.steps.append(routing.admin("placement.unsharded", {"aggregate": 1, "pipeline": stages, "cursor": {}},
                                 placement.cursor([])))
    m.steps.append(owners.primary_row(m.database, routing.SHARD))
    collection_move.inspect(m, owners.SHARD)
    # Labels are unique across both original owners. The old key is _id.
    index = {"name": "label_only", "key": {"label": 1}, "unique": True}
    request = {"createIndexes": m.collection, "indexes": [index], "$db": m.database}
    m.steps.append(Step((*routing.WIRE, "reshape.free"), request, ok()))
    m.state.catalog.indexes[index["name"]] = index
    for row in (partitions.row(24), {**partitions.row(25), "label": partitions.row(-1)["label"]}):
        collection_move.mutation(m, {"insert": m.collection, "documents": [row]})
    collection_move.inspect(m, owners.SHARD)
    return m, t.ns


def independent(plan, index):
    step = plan.steps[index - 1]
    if not step.request or step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def histories(*, driver):
    for factory in (move, unshard):
        name = "recipient_type_" + factory.__name__
        m, ns = factory(("c_" if driver else "w_") + name)
        plan = History(name, m.finish().steps, replica.SHARDS)
        if driver:
            steps = tuple(join_chunks(s, ns) if s.request.get("find") == "chunks" else s
                          for s in plan.steps if not s.on_member and type(s) is not owners.DataStep)
            plan = monitored(replace(plan, steps=steps), CLIENT)
        yield plan
