"""Operation lifetimes and key replacement on a single donor/recipient shard."""

from copy import deepcopy
from dataclasses import replace

from . import replica
from .client import simple_commands
from .histories import read_all
from .placement import RANGE, SIMPLE, WIRE, Placement, cursor
from .ranges import Zones
from .refinement import Refinement, finish
from .routing import SHARD, admin
from .terms import (Bind, Contains, Elements, Kind, Number, OneOf, OrderedDocument, Ref, SourceReview,
                    Step, WallDelay, fail, ok, require)


NEW = {"v": 1}
FIVE_MINUTES_MS = 300_000


def toggle(start):
    command = "balancerStart" if start else "balancerStop"
    return admin("reshape.toggle", {command: 1}, ok())


def command(p, same=False):
    require(p.key == RANGE and p.migratable and p.balancing and len(p.m.state.data) >= 3,
            "existing populated, migratable collection")
    key = RANGE if same else NEW
    body = {"reshardCollection": p.ns, "key": key, "unique": False, "numInitialChunks": 1}
    if same:
        body["forceRedistribution"] = True
    return body


def publish(p, key):
    require(p.key == RANGE and key == NEW and "auto" not in p.catalog, "fresh replacement")
    p.key = key.copy()
    p.catalog["auto"] = {"key": p.key, "unique": False, "collation": SIMPLE}


def observe(namespace, key):
    stage = {"$currentOp": {"allUsers": True, "localOps": False}}
    query = {"type": "op", "originatingCommand.reshardCollection": namespace}
    body = {"aggregate": 1, "pipeline": [stage, {"$match": query}], "cursor": {}}
    origin = Contains({"reshardCollection": namespace, "key": OrderedDocument(key)})
    row = Contains({"type": "op", "shard": SHARD, "op": "command", "desc": Kind.NONEMPTY, "ns": namespace,
                    "originatingCommand": origin, "totalOperationTimeElapsedSecs": Kind.NONNEGATIVE})
    live = admin("reshape.observe", body, cursor(Elements(row, minimum=1)))
    return replace(live, pending=cursor([]))


def overlap(action, *, admission=False, after_clone=False):
    from .admission import router_options
    from .resharding_fields import clone_ready
    require(action in ("commit", "abort", "redistribute"), "private resharding schedule")
    require(not (admission and after_clone), "separate option and coordinator schedules")
    prefix = "admit_" if admission else "clone_" if after_clone else "reshape_"
    p = Refinement(prefix + action)
    steps = p.m.steps
    steps.append(toggle(False))
    body = command(p, same=action == "redistribute")
    cancel = action != "commit"
    if action == "commit":
        body.update(numSamplesPerChunk=1, collation=SIMPLE, zones=[])
    # The command is dispatched on its own socket before observation.
    if admission:
        steps.extend(router_options(body))
    start = len(steps)
    steps.append(observe(p.ns, body["key"]))
    p.insert((4, 15))
    if after_clone:
        # The namespace can appear in currentOp before a timestamp
        # has been chosen. Keep the original immediate case as well.
        steps.append(replace(clone_ready(p.ns), rules=(*WIRE, "reshape.ready")))
    decision = "abortReshardCollection" if cancel else "commitReshardCollection"
    if admission:
        steps.extend(router_options({decision: p.ns}))
    steps.append(admin("reshape.abort" if cancel else "reshape.commit", {decision: p.ns}, ok()))
    result = admin("reshape.cancelled" if cancel else "reshape.replace", body, fail() if cancel else ok())
    if after_clone and cancel:
        result = replace(result, rules=(*result.rules, "reshape.abort_code"), expect=fail(341))
    if action == "redistribute":
        result = replace(result, rules=(*result.rules, "reshape.force"))
    steps.append(replace(result, start_before=len(steps) - start))
    if not cancel:
        publish(p, body["key"])
    steps.append(toggle(True))
    p.indexes()
    p.protect("support")
    p.insert((5, 20))
    return finish(p)


def automatic():
    p = Refinement("reshape_timed")
    p.m.steps.append(toggle(False))
    before = Bind("beforeReshard", Kind.WALL_TIME)
    after = WallDelay(Ref(before.name, Kind.WALL_TIME), FIVE_MINUTES_MS)
    p.m.steps.append(admin("reshape.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=before)))
    p.m.steps.append(admin("reshape.replace", command(p), ok()))
    p.m.steps.append(admin("reshape.clock", {"hello": 1}, ok(msg="isdbgrid", localTime=after)))
    publish(p, NEW)
    p.m.steps.append(toggle(True))
    p.indexes()
    p.protect("support")
    return finish(p)


def ordinary(p):
    require(p.key is None, "unsharded namespace")
    stages = [{"$shardedDataDistribution": {}}, {"$match": {"ns": p.ns}}]
    p.m.steps.append(admin("placement.unsharded", {"aggregate": 1, "pipeline": stages, "cursor": {}}, cursor([])))
    read_all(p.m)


def unshard(label, explicit, *, before_unshard=None):
    p = Refinement("unshard_" + label)
    p.m.steps.append(toggle(False))
    if before_unshard is not None:
        before_unshard(p)
    request = {"unshardCollection": p.ns}
    if explicit:
        request["toShard"] = SHARD
        before = Bind("beforeUnshard", Kind.WALL_TIME)
        after = WallDelay(Ref(before.name, Kind.WALL_TIME), FIVE_MINUTES_MS)
        p.m.steps.append(admin("reshape.single_clock", {"hello": 1}, ok(msg="isdbgrid", localTime=before)))
    p.m.steps.append(admin("reshape.single", request, ok()))
    if explicit:
        p.m.steps.append(admin("reshape.single_clock", {"hello": 1}, ok(msg="isdbgrid", localTime=after)))
    p.key = None
    p.m.steps.append(toggle(True))
    ordinary(p)
    # This unique key omits the old shard key. Its admission independently
    # tests the absence of a shard-key prefix requirement.
    index = {"name": "ordinary", "key": NEW, "unique": True}
    build = {"createIndexes": p.c, "indexes": [index], "$db": p.db}
    p.m.steps.append(Step((*WIRE, "reshape.free"), build, ok()))
    p.catalog[index["name"]] = index
    p.insert((4, 20))
    if explicit:
        p.m.issue({"insert": p.c, "documents": [{"_id": 5, "code": 30, "v": 10}]})
    ordinary(p)
    return p.finish()


def local_request(ns):
    active = {"type": "op", "active": True, "op": "command"}
    query = {**active, "command.unshardCollection": ns, "secs_running": {"$gte": 1}}
    stage = {"$currentOp": {"allUsers": True, "localOps": True, "idleConnections": False}}
    pipeline = [stage, {"$match": query}]
    row = Contains({**active, "command": Contains({"unshardCollection": ns, "$db": "admin"}),
                    "secs_running": Kind.POSITIVE})
    step = admin("reshape.local", {"aggregate": 1, "pipeline": pipeline, "cursor": {}}, cursor([row]))
    return replace(step, pending=cursor([]))


def stop_unshard(*, admission=False):
    from .admission import router_options
    p = Refinement("admit_unshard" if admission else "unshard_stop")
    steps = p.m.steps
    steps.append(toggle(False))
    body = {"unshardCollection": p.ns, "toShard": SHARD}
    if admission:
        steps.extend(router_options(body))
    start = len(steps)
    steps.append(local_request(p.ns))
    for name in ("abortMoveCollection", "abortUnshardCollection"):
        steps.append(Step((*WIRE, "reshape.stop_scope"), {name: p.ns, "$db": p.db}, fail()))
    p.insert((4, 15))
    stop = {"abortUnshardCollection": p.ns}
    if admission:
        steps.extend(router_options(stop))
    steps.append(admin("reshape.stop", stop, ok()))
    original = admin("reshape.stopped", body, fail())
    steps.append(replace(original, start_before=len(steps) - start))
    steps.append(toggle(True))
    p.indexes()
    p.protect("support")
    p.insert((5, 20))
    return finish(p)


def invalid():
    p = Refinement("ineligible")
    p.m.steps.append(toggle(False))
    p.m.steps.append(admin("reshape.unique", {**command(p), "unique": True}, fail(2)))
    p.m.steps.append(admin("reshape.move_sharded", {"moveCollection": p.ns, "toShard": SHARD}, fail()))
    p.m.steps.append(admin("reshape.recipient", {"unshardCollection": p.ns, "toShard": "unknown"}, fail()))
    p.m.steps.append(Step((*WIRE, "reshape.admin"), {"unshardCollection": p.ns, "$db": p.db}, fail()))
    p.m.steps.append(toggle(True))
    p.protect("support")
    yield finish(p)

    p = Placement("unshard_already")
    p.insert((1, 2))
    p.m.steps.append(admin("reshape.ordinary", {"unshardCollection": p.ns}, fail()))
    p.m.steps.append(admin("reshape.recipient", {"moveCollection": p.ns, "toShard": "unknown"}, fail()))
    p.m.steps.append(admin("reshape.primary", {"movePrimary": p.db, "to": "unknown"}, fail()))
    ordinary(p)
    yield p.finish()

    p = Zones("unshard")
    p.m.steps.append(toggle(False))
    p.add("Local")
    p.update(0, 20, "Local")
    p.insert((1, 4), (2, 8), (3, 24))
    p.m.steps.append(admin("reshape.tags", {**command(p), "collation": SIMPLE}, fail(2)))
    p.m.steps.append(admin("reshape.zone", {"unshardCollection": p.ns, "toShard": SHARD}, fail()))
    p.remove("Local")
    p.update(0, 20, None)
    p.remove("Local")
    p.m.steps.append(toggle(True))
    yield finish(p)

    yield collation()


def collation():
    p = Placement("reshard_collation", collated=True)
    p.shard(simple=True)
    p.insert((1, 5), (2, 6), (3, 9))
    p.m.steps.append(toggle(False))
    locale = Contains({"locale": "fr", "strength": Number(2, True)})
    options = Contains({"name": p.c, "options": Contains({"collation": locale})})
    lookup = Step((*WIRE, "collation.metadata"), {"listCollections": 1, "filter": {"name": p.c}, "$db": p.db},
                  cursor([options], p.db + ".$cmd.listCollections"))
    p.m.steps.append(lookup)
    wrong = {**command(p), "collation": {"locale": "en_US"}}
    p.m.steps.append(admin("reshape.non_simple", wrong, fail(2)))
    p.indexes()
    previous = p.m.steps[-1]
    # Derive both complete catalogs before the operation. Existing
    # indexes survive replacement and the new shard key needs support.
    changed = deepcopy(p)
    changed.m.state.catalog.indexes["replacement"] = {"key": NEW, "unique": False, "collation": SIMPLE}
    changed.indexes()
    rejected = admin("reshape.catalog", command(p), fail())
    for old, accepted in ((rejected, ok()), (previous, changed.m.steps[-1].expect)):
        result = OneOf((old.expect, accepted), agreement="reshard_default")
        p.m.steps.append(replace(old, rules=(*WIRE, "reshape.catalog"), expect=result,
                                 review=SourceReview("reshape.collation", old.expect)))
    p.m.steps.append(lookup)
    p.m.steps.append(toggle(True))
    p.distribution()
    read_all(p.m)
    return p.finish()


def schedules():
    return tuple(overlap(name) for name in ("commit", "abort", "redistribute"))


def cloned():
    return tuple(overlap(name, after_clone=True) for name in ("commit", "abort", "redistribute"))


def histories():
    yield from invalid()
    yield unshard("explicit", True)
    yield from schedules()
    yield from cloned()
    yield stop_unshard()
    yield automatic()


def clients():
    h = unshard("client", False)
    yield replace(simple_commands(h.name, "client.unshard", h.steps), profile=replica.ROUTER)
