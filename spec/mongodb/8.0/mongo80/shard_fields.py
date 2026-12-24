"""Collection identity, index admission and custom time-series routing options."""

from dataclasses import replace

from . import collection_guards, measurements, placement, redistribution, refinement
from . import series_routing as series, sessions
from .histories import read_all
from .routing import WIRE, admin
from .terms import Bind, Contains, Kind, OrderedDocument, Ref, Step, fail, ok, require

SUITE = "shard-fields"
CURRENT = Ref("current", Kind.UUID)
OTHER = Ref("neighbor", Kind.UUID)
REFINE = "refineCollectionShardKey"


def list_id(p, coll, token):
    body = {"listCollections": 1, "filter": {"name": coll}, "$db": p.db}
    item = Contains({"name": coll, "info": Contains({"uuid": token})})
    p.m.steps.append(Step((*WIRE, "keys.identify"), body, placement.cursor([item], p.db + ".$cmd.listCollections")))


def identify(p, *, neighbor=False):
    list_id(p, p.c, Bind(CURRENT.name, CURRENT.kind, fresh=True))
    if neighbor:
        p.m.steps.append(Step((*WIRE, "keys.identify"), {"create": "other", "$db": p.db}, ok()))
        list_id(p, "other", Bind(OTHER.name, OTHER.kind, fresh=True))


def inspect(p, unique=None):
    fields = {"uuid": CURRENT, "key": OrderedDocument(p.key)}
    if unique is not None:
        fields["unique"] = unique
    request = {"find": "collections", "filter": {"_id": p.ns},
               "projection": {"_id": 0, **dict.fromkeys(fields, 1)}, "$db": "config"}
    p.m.steps.append(Step((*WIRE, "keys.persist"), request, placement.cursor([Contains(fields)], "config.collections")))
    list_id(p, p.c, CURRENT)


def identity(command, label):
    require(command in ("shardCollection", REFINE, "reshardCollection"), "collection DDL")
    require(label in ("current", "other", "unused") and
            (command != "reshardCollection" or label != "current"), "UUID guard variant")
    name = "keys_" + command.lower() + "_" + label
    if command == "shardCollection":
        p = placement.Placement(name)
        p.index()
        p.insert((1, 2), (2, 5))
        key = placement.RANGE
    else:
        p = refinement.Refinement(name)
        key = refinement.EXTENDED if command == REFINE else redistribution.NEW
        p.build("candidate", key)
    identify(p, neighbor=label == "other")
    token = {"other": OTHER, "unused": sessions.UNUSED, "current": CURRENT}[label]
    request = {command: p.ns, "key": key, "collectionUUID": token}
    if command == "reshardCollection":
        request["numInitialChunks"] = 1
    if label == "current":
        p.m.steps.append(admin("keys.match", request, ok()))
        p.key = key
    else:
        actual = "other" if label == "other" else None
        p.m.steps.append(admin("keys.mismatch", request, collection_guards.mismatch(p.m, token, actual, command)))
        if actual:
            list_id(p, actual, token)
    if p.key is None:
        list_id(p, p.c, CURRENT)
        p.indexes()
        redistribution.ordinary(p)
        return p.finish()
    inspect(p)
    return refinement.finish(p)


def automatic(implicit):
    p = placement.Placement("key_implicit_" + str(int(implicit)))
    body = {"shardCollection": p.ns, "key": placement.RANGE, "implicitlyCreateIndex": implicit}
    if not implicit:
        p.m.steps.append(admin("keys.required", body, fail(6373200)))
        p.indexes()
        p.index()
    p.shard()
    step = p.m.steps[-1]
    p.m.steps[-1] = replace(step, request={**body, "$db": "admin"}, rules=(*step.rules, "keys.implicit"))
    p.insert((1, 4), (2, 5))
    return refinement.finish(p)


def uniqueness(enforce):
    p = placement.Placement("key_unique_" + str(int(enforce)))
    p.index(unique=enforce)
    p.insert((1, 4), (2, 5))
    extended = {"key": refinement.EXTENDED, "name": "candidate"}
    if enforce:
        extended["unique"] = True
    p.m.state.catalog.indexes["candidate"] = extended
    body = {"createIndexes": p.c, "indexes": [extended], "$db": p.db}
    p.m.steps.append(Step((*WIRE, "keys.unique"), body, ok(numIndexesBefore=2, numIndexesAfter=3)))
    identify(p)
    opts = {"enforceUniquenessCheck": enforce}
    request = {"shardCollection": p.ns, "key": placement.RANGE, "unique": True,
               "implicitlyCreateIndex": False, **opts}
    p.m.steps.append(admin("keys.unique", request, ok()))
    p.key = placement.RANGE
    inspect(p, True)
    extend = {REFINE: p.ns, "key": refinement.EXTENDED, **opts}
    if enforce:
        p.m.steps.append(admin("keys.prior", extend, fail(72)))
        inspect(p, True)
        p.indexes()
        body = {"dropIndexes": p.c, "index": "support", "$db": p.db}
        p.m.steps.append(Step((*WIRE, "keys.prior"), body, ok()))
        del p.m.state.catalog.indexes["support"]
        p.indexes()
    p.m.steps.append(admin("keys.unique", extend, ok()))
    p.key = refinement.EXTENDED
    inspect(p, True)
    return refinement.finish(p)


def initial_chunks(count):
    p = placement.Placement("key_initial_" + str(count))
    identify(p)
    p.shard(placement.HASH)
    step = p.m.steps[-1]
    body = step.request if count is None else {**step.request, "numInitialChunks": count}
    p.m.steps[-1] = replace(step, request=body, rules=(*step.rules, "keys.removed"))
    inspect(p)
    request = {"find": "chunks", "filter": {"uuid": CURRENT}, "projection": {"_id": 0, "shard": 1},
               "$db": "config"}
    rows = [{"shard": placement.SHARD}]
    p.m.steps.append(Step((*WIRE, "keys.removed"), request, placement.cursor(rows, "config.chunks")))
    p.insert((1, 4), (2, 5))
    return refinement.finish(p)


def series_case(label, custom):
    s = series.Routed("bucket_" + label)
    opts = {"timeField": "timestamp", "metaField": "metadata", **custom}
    key = {"metadata.sensorId": 1}
    if measurements.valid({"timeseries": opts}):
        if custom == measurements.CUSTOM:
            for field in measurements.CUSTOM:
                for value in (0, 31536001):
                    request = {"shardCollection": s.namespace, "key": key,
                               "timeseries": {**opts, field: value}}
                    s.steps.append(admin("keys.invalid_bucket", request, fail()))
                    s.catalog()
        s.shard(key, opts)
        step = s.steps[-1]
        s.steps[-1] = replace(step, rules=(*step.rules, "keys.bucket"))
        s.catalog()
        s.verify_indexes()
        s.insert([series.reading(2), series.reading(1)])
        s.find()
    else:
        request = {"shardCollection": s.namespace, "key": key, "timeseries": opts}
        s.steps.append(admin("keys.invalid_bucket", request, fail()))
        s.catalog()
    return s.finish()


def histories():
    for command in ("shardCollection", REFINE, "reshardCollection"):
        for label in ("current", "other", "unused"):
            if command != "reshardCollection" or label != "current":
                yield identity(command, label)
    for mode in False, True:
        yield automatic(mode)
        yield uniqueness(mode)
    for count in None, 0, 4:
        yield initial_chunks(count)
    for label, custom in (("custom", measurements.CUSTOM), ("span", {"bucketMaxSpanSeconds": 60}),
                          ("round", {"bucketRoundingSeconds": 60}),
                          ("unequal", {**measurements.CUSTOM, "bucketRoundingSeconds": 60}),
                          ("mixed", {**measurements.CUSTOM, "granularity": "seconds"}),
                          ("max", dict.fromkeys(measurements.CUSTOM, 31536000)),
                          ("too_long", dict.fromkeys(measurements.CUSTOM, 31536001)),
                          ("zero", dict.fromkeys(measurements.CUSTOM, 0))):
        yield series_case(label, custom)
