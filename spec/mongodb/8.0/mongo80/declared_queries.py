"""Single-field controls for query wrappers, external streams and shard analysis."""

from dataclasses import replace

from . import analysis_command, external_pipes, legacy_fields as legacy
from . import replica, routing, shard_analysis, shard_streams
from .declared_catalog import rejected
from .option_pairs import monitored
from .terms import History


SUITE = "declaration-queries"
PREFIX = "typed_query_"
EXTERNAL = external_pipes.OPTION
SOURCES = (EXTERNAL, EXTERNAL + "[].collName", EXTERNAL + "[].dataSources",
           EXTERNAL + "[].dataSources[].url")
PREF = "$readPreference"
DISTRIBUTION = "readWriteDistribution"
OPTIONS = "$queryOptions"


def feeds():
    for path in SOURCES:
        base = external_pipes.paged()
        control, more = base.steps
        bad = rejected(control, path, "declaration.source_type")
        name = PREFIX + path.split(".")[-1].lstrip("$_")
        # Only the valid command can open the private, predeclared feed.
        yield History(name, (bad, control, more), external_pipes.PROFILE)


def targeted():
    base = shard_streams.isolated("collection", routing.SHARD, suffix="_typed")
    steps = list(base.steps)
    i = next(i for i, step in enumerate(steps) if shard_streams.OPTION in step.request)
    steps.insert(i, rejected(steps[i], shard_streams.OPTION, "declaration.target_type"))
    return replace(base, name=PREFIX + "target", steps=tuple(steps))


def wrappers(command, side):
    plan = legacy.read(command, OPTIONS, {}, "typed_" + side)
    seed, valid = plan.steps
    bad = rejected(valid, OPTIONS, "declaration.wrapper_type")
    read = legacy.Case(valid.request["$db"].removeprefix("legacy_"))
    read.check([legacy.ONE, legacy.TWO])
    return History(PREFIX + command, (seed, bad, valid, *read.steps))


def analysis(path, side):
    label = "primary" if path == PREF else "repeated"
    m = shard_analysis.fixture(label, "replica", prefix="typed_" + side + "_")
    field = "_id" if path == PREF else "code"
    options = {DISTRIBUTION: False, "sampleRate": 1.0}
    if path == PREF:
        options[PREF] = {"mode": "primary"}
    control = analysis_command.command(m.database + "." + m.collection, field, list(m.state.data.values()), **options)
    bad = rejected(control, path, "declaration.analyze_type")
    bad = replace(bad, expect=replace(bad.expect, absent=(*bad.expect.absent, *analysis_command.OUTPUT)))
    m.steps.extend((bad, control))
    analysis_command.readback(m)
    return replace(m.finish(), name=PREFIX + label)


def independent(plan, index):
    if plan.profile in (replica.SHARDS, external_pipes.PROFILE):
        return False
    return plan.profile != "replica" or index > 2


def histories(*, driver):
    side = "c" if driver else "w"
    for plan in (wrappers("count", side), wrappers("aggregate", side), analysis(DISTRIBUTION, side)):
        yield monitored(plan, "client.declared_queries") if driver else plan
    if not driver:
        yield analysis(PREF, side)
        yield from feeds()
        yield targeted()
