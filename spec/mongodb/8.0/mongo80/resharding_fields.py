"""Release range restrictions and idempotent resharding with separate identifiers."""

from dataclasses import replace

from . import placement, redistribution as reshape, refinement, sessions, shard_fields as guard
from .routing import SHARD, WIRE, admin
from .terms import Bind, BsonLimit, Kind, OrderedDocument, Ref, Step, fail, ok, require

SUITE = "resharding-fields"
NEXT = Ref("replacement", Kind.UUID)
LEFT, RIGHT = {"v": BsonLimit.MIN_KEY}, {"v": BsonLimit.MAX_KEY}
WHOLE = {"min": LEFT, "max": RIGHT}
ZONE = "Initial"
PRESET = {"recipientShardId": SHARD, **WHOLE}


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


def rejection(label, opts, code):
    p = refinement.Refinement("distribution_" + label)
    guard.identify(p)
    # The preset form conflicts with the explicit number of initial chunks.
    p.m.steps.append(admin("layout." + ("preset" if label == "preset" else "invalid"),
                           {**reshape.command(p), **opts}, fail(code)))
    guard.inspect(p)
    return refinement.finish(p)


def config(p, table, query, row):
    request = {"find": table, "filter": query, "projection": {"_id": 0, **dict.fromkeys(row, 1)}, "$db": "config"}
    p.m.steps.append(Step((*WIRE, "layout.catalog"), request, placement.cursor([row], "config." + table)))


def submit(mode):
    require(mode in ("interval", "implicit", "zone"), "one recipient map")
    p = refinement.Refinement("replacement_" + mode)
    steps = p.m.steps
    steps.append(reshape.toggle(False))
    guard.identify(p)
    body = reshape.command(p)
    if mode == "zone":
        steps.append(admin("zone.add", {"addShardToZone": SHARD, "zone": ZONE}, ok()))
        body.update(zones=[{"zone": ZONE, **WHOLE}])
    else:
        body.update(shardDistribution=[{"shard": SHARD, **(WHOLE if mode == "interval" else {})}])
    if mode == "interval":
        body["reshardingUUID"] = sessions.UNUSED
    command = {**body, "collectionUUID": guard.CURRENT}
    start = len(steps)
    steps.append(reshape.observe(p.ns, reshape.NEW))
    p.insert((4, 15))
    steps.append(admin("reshape.commit", {"commitReshardCollection": p.ns}, ok()))
    result = admin("layout.replace", command, ok())
    steps.append(replace(result, start_before=len(steps) - start))
    reshape.publish(p, reshape.NEW)
    guard.list_id(p, p.c, Bind(NEXT.name, NEXT.kind, fresh=True))
    if mode == "interval":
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
    return refinement.finish(p)


def active():
    return [submit(mode) for mode in ("interval", "implicit", "zone")]


def histories():
    for item in invalid():
        yield rejection(*item)
    yield from active()
