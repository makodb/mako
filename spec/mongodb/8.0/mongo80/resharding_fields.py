"""Release range restrictions and idempotent resharding with separate identifiers."""

from dataclasses import replace

from . import placement, redistribution as reshape, refinement, replica, routing, sessions, shard_fields as guard
from .declared_catalog import rejected
from .histories import read_all
from .routing import SHARD, WIRE, admin
from .terms import Binary, Bind, BsonLimit, Kind, OrderedDocument, Ref, Step, fail, ok, require, same_pattern

SUITE = "resharding-fields"
CONTROL = "preset-resharding"
NEXT = Ref("replacement", Kind.UUID)
LEFT, RIGHT = {"v": BsonLimit.MIN_KEY}, {"v": BsonLimit.MAX_KEY}
WHOLE = {"min": LEFT, "max": RIGHT}
ZONE = "Initial"
PRESET = {"recipientShardId": SHARD, **WHOLE}
CLONE_ID = Binary(bytes.fromhex("0dd2f04a09f4464c854658eed6612742"), 4)


def invalid():
    a, b = {"v": 15}, {"v": 25}
    for label, limits in (
            ("partial", [{"min": LEFT}, {"max": RIGHT}]),
            ("old", [{"min": {"code": BsonLimit.MIN_KEY}, "max": {"code": BsonLimit.MAX_KEY}}]),
            ("mixed", [{}, WHOLE]),
            ("low", [{"min": a, "max": RIGHT}]),
            ("high", [{"min": LEFT, "max": b}]),
            ("gap", [{"min": LEFT, "max": a}, {"min": b, "max": RIGHT}]),
            ("overlap", [{"min": LEFT, "max": b}, {"min": a, "max": RIGHT}])):
        yield label, {"shardDistribution": [{"shard": SHARD, **bounds} for bounds in limits]}, 72
    yield "missing", {"shardDistribution": [{"shard": "unknown", **WHOLE}]}, 70
    yield "zone", {"zones": [{"zone": "Unknown", "min": a, "max": b}]}, 405
    yield "preset", {"_presetReshardedChunks": [PRESET]}, 2
    yield "disabled", {"_presetReshardedChunks": [PRESET]}, None


def rejection(label, opts, code):
    p = refinement.Refinement("distribution_" + label)
    guard.identify(p)
    # Separate the conflicting chunk count from the test command requirement.
    body = reshape.command(p)
    if label == "disabled":
        del body["numInitialChunks"]
    rule = label if label in ("preset", "disabled") else "invalid"
    p.m.steps.append(admin("layout." + rule, {**body, **opts}, fail(code)))
    guard.inspect(p)
    return refinement.finish(p)


def config(p, table, query, row):
    request = {"find": table, "filter": query, "projection": {"_id": 0, **dict.fromkeys(row, 1)}, "$db": "config"}
    p.m.steps.append(Step((*WIRE, "layout.catalog"), request, placement.cursor([row], "config." + table)))


def clone_ready(ns):
    row = {"ns": ns, "cloneTimestamp": Kind.LOGICAL_TIME}
    request = {"find": "reshardingOperations", "filter": {"ns": ns, "cloneTimestamp": {"$exists": True}},
               "projection": {"_id": 0, **dict.fromkeys(row, 1)}, "$db": "config"}
    table = "config.reshardingOperations"
    return Step((*WIRE, "layout.clone"), request, placement.cursor([row], table),
                pending=placement.cursor([], table))


TYPES = {
    "interval": ("collectionUUID", "reshardingUUID", "shardDistribution", "shardDistribution[].min",
                 "shardDistribution[].max", "shardDistribution[].shard"),
    "zone": ("zones[].zone", "zones[].min", "zones[].max"),
    "preset": ("_presetReshardedChunks", "_presetReshardedChunks[].min", "_presetReshardedChunks[].max",
               "_presetReshardedChunks[].recipientShardId"),
}


def check_before_replacement(p, mode, control):
    # No background dispatch or commit is permitted for a malformed
    # declaration. Check the original key, collection and data each time.
    for path in TYPES.get(mode, ()):
        step = rejected(control, path, "declaration.reshard_" + mode)
        p.m.steps.append(step)
        guard.inspect(p)
        p.indexes()
        p.distribution()
        read_all(p.m)


def submit(mode):
    interval = mode in ("interval", "clone")
    require(interval or mode in ("implicit", "zone", "preset"), "one recipient map")
    p = refinement.Refinement("replacement_" + mode)
    steps = p.m.steps
    steps.append(reshape.toggle(False))
    guard.identify(p)
    body = reshape.command(p)
    if mode == "preset":
        del body["numInitialChunks"]
        body["_presetReshardedChunks"] = [PRESET]
    elif mode == "zone":
        steps.append(admin("zone.add", {"addShardToZone": SHARD, "zone": ZONE}, ok()))
        body.update(zones=[{"zone": ZONE, **WHOLE}])
    else:
        body.update(shardDistribution=[{"shard": SHARD, **(WHOLE if interval else {})}])
    if interval:
        body["reshardingUUID"] = CLONE_ID if mode == "clone" else sessions.UNUSED
    command = {**body, "collectionUUID": guard.CURRENT}
    result = admin("layout.control" if mode == "preset" else "layout.replace", command, ok())
    check_before_replacement(p, mode, result)
    start = len(steps)
    steps.append(reshape.observe(p.ns, reshape.NEW))
    p.insert((4, 15))
    if mode == "clone":
        steps.append(clone_ready(p.ns))
    steps.append(admin("reshape.commit", {"commitReshardCollection": p.ns}, ok()))
    steps.append(replace(result, start_before=len(steps) - start))
    reshape.publish(p, reshape.NEW)
    guard.list_id(p, p.c, Bind(NEXT.name, NEXT.kind, fresh=True))
    if interval:
        # The source precondition applied to the old collection only. Repeat
        # the operation identifier even on forced same-key redistribution.
        for extra in ({}, {"forceRedistribution": True}):
            steps.append(admin("layout.repeat", {**body, **extra}, ok()))
            guard.list_id(p, p.c, NEXT)
    config(p, "collections", {"_id": p.ns}, {"uuid": NEXT, "key": OrderedDocument(reshape.NEW)})
    config(p, "chunks", {"uuid": NEXT}, {"shard": SHARD, **WHOLE})
    if mode == "zone":
        config(p, "tags", {"ns": p.ns}, {"tag": ZONE, **WHOLE})
    steps.append(reshape.toggle(True))
    p.insert((5, 20))
    plan = refinement.finish(p)
    return replace(plan, profile=replica.PRESET) if mode == "preset" else plan


def controlled():
    setup = replace(routing.bootstrap(), profile=replica.PRESET, name=replica.SETUPS[replica.PRESET])
    return [setup, submit("preset")]


def active():
    return [submit(mode) for mode in ("interval", "clone", "implicit", "zone")]


def issued(plan, index):
    """The next reply belongs to a replacement dispatched before the commit request."""
    if type(index) is not int or not 0 < index < len(plan.steps):
        return False
    commit, original = plan.steps[index-1:index+1]
    return (commit.command == "commitReshardCollection" and original.command == "reshardCollection"
            and original.start_before > 1 and not {"layout.control", "layout.replace"}.isdisjoint(original.rules)
            and any(same_pattern(plan, p) for p in (*active(), submit("preset"))))


def histories():
    for item in invalid():
        yield rejection(*item)
    yield from active()
