"""Single-field controls for query wrappers, external streams and shard analysis."""

from dataclasses import replace

from . import analysis_command, external_pipes, legacy_fields as legacy
from . import replica, routing, shard_analysis, shard_streams
from .declared_catalog import rejected
from .option_pairs import malformed, monitored
from .terms import History, Step, fail


SUITE = "declaration-queries"
PREFIX = "typed_query_"
EXTERNAL = external_pipes.OPTION
FORMATS = (EXTERNAL + "[].dataSources[].fileType", EXTERNAL + "[].dataSources[].storageType")
SOURCES = (EXTERNAL, EXTERNAL + "[].collName", EXTERNAL + "[].dataSources",
           EXTERNAL + "[].dataSources[].url", *FORMATS)
PREF = "$readPreference"
DISTRIBUTION = "readWriteDistribution"
OPTIONS = "$queryOptions"
REPLAY = "oplogReplay"


def feeds():
    for path in SOURCES:
        base = external_pipes.paged()
        control, more = base.steps
        if path in FORMATS:
            bad = Step(("wire.frame", "wire.body", "pipes.invalid"), malformed(control.request, path, "unknown"),
                       fail(2))
        else:
            bad = rejected(control, path, "declaration.source_type")
        name = PREFIX + path.split(".")[-1].lstrip("$_")
        # Only the valid command can open the private, predeclared feed.
        yield History(name, (bad, control, more), external_pipes.PROFILE)


def targeted():
    base = shard_streams.isolated("collection", routing.SHARD, suffix="_typed")
    steps = list(base.steps)
    i = next(i for i, step in enumerate(steps) if shard_streams.OPTION in step.request)
    control = steps[i]
    bad = rejected(control, shard_streams.OPTION, "declaration.target_type")
    selector = malformed(control.request, shard_streams.OPTION + ".shard", 42)
    steps[i:i] = [bad, Step((*routing.WIRE, "target.invalid"), selector, fail(14))]
    return replace(base, name=PREFIX + "target", steps=tuple(steps))


def wrappers(command, side):
    field, value, rule = ((REPLAY, False, "declaration.oplog_flag_type") if command == "find"
                          else (OPTIONS, {}, "declaration.wrapper_type"))
    plan = legacy.read(command, field, value, "typed_" + side)
    seed, valid = plan.steps
    bad = rejected(valid, field, rule)
    read = legacy.Case(valid.request["$db"].removeprefix("legacy_"))
    read.check([legacy.ONE, legacy.TWO])
    return History(PREFIX + command, (seed, bad, valid, *read.steps))


def analysis(path, side):
    label = {PREF: "primary", DISTRIBUTION: "repeated", "key": "key"}[path]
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
    for plan in (wrappers("count", side), wrappers("aggregate", side), analysis(DISTRIBUTION, side),
                 wrappers("find", side), analysis("key", side)):
        yield monitored(plan, "client.declared_queries") if driver else plan
    if not driver:
        yield analysis(PREF, side)
        yield from feeds()
        yield targeted()
