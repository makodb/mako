"""Check the same transfer by one-field mutations, metadata and local residence."""

from dataclasses import replace

from . import interval_moves, owners, partition_moves, partitions, placement, replica, routing
from .operator_trials import failure
from .option_pairs import malformed, monitored, rejection
from .range_option_pairs import join_chunks
from .terms import BsonLimit, History, Kind, Number, Ref, Step, ok, require


SUITE = "move-option-types"
SCOPE = {"moveChunk": ("find", "bounds", "to", "forceJumbo", "_secondaryThrottle", "_waitForDelete", "writeConcern"),
         "moveRange": ("toShard", "min", "max", "forceJumbo", "secondaryThrottle", "writeConcern")}
SELECTORS = ("find", "bounds", "aligned", "inside")


def layout(t):
    edges = [BsonLimit.MIN_KEY, *t.map.cuts, BsonLimit.MAX_KEY]
    rows = [{"min": {"_id": left}, "max": {"_id": right}, "shard": shard}
            for left, right, shard in zip(edges[:-1], edges[1:], t.map.shards, strict=True)]
    query = {"find": "chunks", "filter": {"uuid": Ref("partitionId", Kind.UUID)}, "sort": {"min": 1},
             "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1}, "$db": "config"}
    t.m.steps.append(Step((*routing.WIRE, "option.move_layout"), query, placement.cursor(rows, "config.chunks")))
    partitions.resident(t.m, t.map)


def merged(t):
    partitions.issue(t.m, {"find": t.m.collection, "sort": {"_id": 1}}, merge=True)


def transfer(selector, *, driver):
    require(selector in SELECTORS, "one point, two exact limits, or a range")
    name = "move_type_" + selector
    label = ("c_" if driver else "w_") + name
    t = partition_moves.Transfer("right", name=label, distribute=False)
    layout(t)
    merged(t)
    m = t.m
    low, high = (1, 11) if selector == "inside" else (0, 20)
    a, b = {"_id": low}, {"_id": high}
    chunk = selector in ("find", "bounds")
    if chunk:
        target = "to"
        choice = {"find": a} if selector == "find" else {"bounds": [a, b]}
        cmd = {"moveChunk": t.ns, **choice, target: owners.SHARD, "_secondaryThrottle": True, "_waitForDelete": True}
    else:
        target = "toShard"
        cmd = {"moveRange": t.ns, "min": a, "max": b, target: owners.SHARD,
               "secondaryThrottle": True, "waitForDelete": True}
    cmd.update(forceJumbo=False, writeConcern={"w": 1})
    control = routing.admin("option.move_accept", cmd, ok())
    for path in SCOPE[control.command]:
        if path not in cmd:
            continue
        m.steps.append(rejection(routing.WIRE, control.request, path, "option.move_type"))
        layout(t)
        if path in ("_secondaryThrottle", "_waitForDelete", "secondaryThrottle"):
            for bad in (None, "abc"):
                request = {**control.request, path: bad}
                m.steps.append(Step((*routing.WIRE, "option.move_bool"), request, failure(None), invalid_type=path))
                layout(t)
    if not chunk:
        # The IDL also declares this field. It has no separate manual table row.
        body = malformed(control.request, "waitForDelete")
        m.steps.append(Step((*routing.WIRE, "option.range_wait"), body, failure(None)))
        layout(t)
        m.steps.append(routing.admin("migration.shard_name", {**cmd, target: ""}, failure(None)))
        layout(t)
        merged(t)
    missing = {**cmd, target: "unregistered"}
    m.steps.append(routing.admin("migration.target", missing, failure(None)))
    layout(t)
    merged(t)
    m.steps.append(control)
    if chunk:
        request, accepted = t.map.move(owners.SHARD, **({"point": low} if selector == "find" else {"bounds": (low, high)}))
        require(accepted and request == choice, "same bounded chunk selected for migration")
    else:
        interval_moves.selection(t.map, low, high)
    return arrival(t, name, low, high, driver=driver)


def arrival(t, name, low, high, *, driver):
    """Check the new owner, boundary reads and writes on both sides."""
    m = t.m
    layout(t)
    merged(t)
    for key in (low - 1, low, high - 1, high):
        partitions.issue(m, {"find": m.collection, "filter": {"_id": key}})
    for key in (low + 1 if low else 18, 24):
        partitions.issue(m, {"insert": m.collection, "documents": [partitions.row(key)]})
    layout(t)
    merged(t)
    m.steps.append(owners.primary_row(m.database, routing.SHARD))
    plan = History(name, m.finish().steps, replica.SHARDS)
    if not driver:
        return plan
    steps = tuple(join_chunks(s, t.ns) if s.request.get("find") == "chunks" else s
                  for s in plan.steps if not s.on_member and type(s) is not owners.DataStep)
    return monitored(replace(plan, steps=steps), "client.move_option")


def independent(plan, index):
    step = plan.steps[index - 1]
    if not step.request or step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def histories(*, driver):
    for kind in SELECTORS:
        yield transfer(kind, driver=driver)
