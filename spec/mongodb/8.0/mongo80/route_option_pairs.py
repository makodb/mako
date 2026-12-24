"""Single-field options on a private router and one config shard."""

from dataclasses import replace

from . import cluster_catalog as catalog, concern_options, placement, redistribution, refinement
from . import series_routing as series, shard_fields as identity
from .client import ComparedCall
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .routing import WIRE, admin
from .terms import Contains, Kind, Long, Number, Step, ok, require


SUITE = "route-option-types"
SHARD = ("key", "unique", "collation", "presplitHashedZones")
SERIES = ("timeseries", "timeseries.timeField", "timeseries.metaField", "timeseries.granularity")
REPLACE = ("key", "unique", "numInitialChunks", "numSamplesPerChunk", "collation", "zones", "forceRedistribution")
CONFIG = ("chunkSize", "defragmentCollection", "enableAutoMerger", "enableBalancing")
CHECK = ("checkIndexes", "cursor", "cursor.batchSize", "dbMetadataLockMaxTimeMS")
SCOPE = {"shardCollection": SHARD + SERIES, "reshardCollection": REPLACE,
         "configureCollectionBalancing": CONFIG, "setAllowMigrations": ("allowMigrations",),
         "checkMetadataConsistency": CHECK, "balancerStart": ("maxTimeMS",), "balancerStop": ("maxTimeMS",)}


def rejects(steps, control, paths, *after):
    require(set(paths) <= set(SCOPE[control.command]), "single-field routing option")
    for path in paths:
        steps.append(rejection(WIRE, control.request, path, "option.route_type"))
        steps.extend(after)


def ordinary(label):
    p = placement.Placement(label)
    p.index(unique=True)
    p.insert((1, 10), (2, 20), (3, 30))
    catalog.identity(p.m)
    before = catalog.describe(p.m, p=p)
    p.indexes()
    indexes = p.m.steps[-1]
    p.shard(unique=True, simple=True, presplit=False)
    steps = p.m.steps
    control = steps.pop()
    rejects(steps, control, SHARD, before, indexes)
    steps.extend((control, catalog.describe(p.m, p=p, shards=True)))
    return refinement.finish(p)


def measurements(label):
    s = series.Routed(label)
    s.catalog()
    empty = s.steps[-1]
    s.shard({"metadata.sensorId": 1}, series.declaration())
    control = s.steps.pop()
    rejects(s.steps, control, SERIES, empty)
    opts = {**control.request["timeseries"], "granularity": "weeks"}
    bad = {**control.request, "timeseries": opts}
    s.steps.extend((Step((*WIRE, "option.route_granularity"), bad, failure(None)), empty, control))
    s.catalog()
    s.verify_indexes()
    s.insert([series.reading(2), series.reading(1)])
    s.find()
    return s.finish()


def unchanged(label):
    p = refinement.Refinement(label)
    identity.identify(p)
    body = redistribution.command(p, same=True)
    body.update(forceRedistribution=False, numSamplesPerChunk=1, collation=placement.SIMPLE, zones=[])
    control = admin("option.same_key", body, ok())
    for path in REPLACE:
        rejects(p.m.steps, control, (path,))
        identity.inspect(p)
    p.m.steps.append(control)
    identity.inspect(p)
    return refinement.finish(p)


def metadata(label):
    p = refinement.Refinement(label)
    steps = p.m.steps
    control = placement.consistency(p.ns, p.db, p.c, checkIndexes=True, cursor={"batchSize": 5},
                                    dbMetadataLockMaxTimeMS=10000)
    rejects(steps, control, CHECK)
    for n in (-1, Long(2**31)):
        cmd = {**control.request, "dbMetadataLockMaxTimeMS": n}
        steps.append(Step((*WIRE, "option.route_timeout"), cmd, failure(None)))
    steps.append(control)
    limit = {**control.request, "dbMetadataLockMaxTimeMS": 2**31 - 1}
    steps.append(replace(control, rules=(*control.rules, "option.route_timeout"), request=limit))
    return refinement.finish(p)


def configure(label):
    p = refinement.Refinement(label)
    steps = p.m.steps
    catalog.identity(p.m)

    def status():
        return catalog.describe(p.m, p=p, shards=True, balancingConfiguration=True)

    initial = status()
    steps.append(initial)
    p.set_options(chunkSize=256, defragmentCollection=False, enableAutoMerger=False, enableBalancing=False)
    control = steps.pop()
    rejects(steps, control, CONFIG, initial)
    steps.extend((control, status()))
    p.set_options(chunkSize=512, enableAutoMerger=True, enableBalancing=True)
    steps.append(status())
    prior = concern_options.metadata(p)
    p.migrations(False)
    off = steps.pop()
    rejects(steps, off, ("allowMigrations",), prior)
    steps.extend((off, concern_options.metadata(p)))
    p.migrations(True)
    steps.append(prior)
    return refinement.finish(p)


def balance(label):
    plan = placement.balancer()
    steps = list(plan.steps[:4])
    for i in (4, 6):
        command, status = plan.steps[i:i+2]
        previous = plan.steps[i-1]
        fields = {**previous.expect.fields, "numBalancerRounds": Kind.NONNEGATIVE}
        still = replace(previous, expect=replace(previous.expect, fields=fields))
        rejects(steps, command, ("maxTimeMS",), still)
        steps.extend((command, status))
    return replace(plan, name=label, steps=tuple(steps))


def client(plan):
    program = monitored(plan, "client.route_option")
    calls = []
    for step, call in zip(plan.steps, program.steps, strict=True):
        if step.review:
            require(step.review.rule == "cluster_catalog.balance", "one independent integer encoding")
            call = replace(call, rules=(*call.rules, "client.route_size"))
            call = ComparedCall.alongside(call, "client.route_integer", Contains({"reply": step.review.expect}))
        calls.append(call)
    return replace(program, steps=tuple(calls))


def independent(plan, index):
    # A type failure consumes no bindings. Do not resume after any missed
    # fixture, catalog result, valid state transition or identity binding.
    step = plan.steps[index - 1]
    if not step.request or step.command not in SCOPE or type(step.expect) is not Contains:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def histories(*, driver):
    for factory in (ordinary, measurements, unchanged, metadata, configure, balance):
        tag = "route_type_" + factory.__name__
        p = replace(factory(("c_" if driver else "w_") + tag), name=tag)
        yield client(p) if driver else p
