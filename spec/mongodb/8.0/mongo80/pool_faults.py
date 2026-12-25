"""Supplement the CMAP relay examples with the original private server controls."""

from dataclasses import replace

from . import fail_points, pool_events as pool, pool_logs, pool_recovery, server_faults
from .terms import Advanced, Bind, Contains, Kind, Metric, OneOf, Ref, ok


SUITE = "pool-faults"
POPULATION = "client.fault_population"
INTERRUPT = "client.fault_in_use"
BASE = "poolEntries"


def positions(program):
    if program.suite == pool.ERROR:
        return (0, 6)
    return (3,) if program.suite == pool.INTERRUPT else (0,)


def compile_program(program):
    step, = program.steps
    req = step.request
    concurrent = program.suite == pool.INTERRUPT
    name = "times" if concurrent else "skip"
    point = {"configureFailPoint": "failCommand", "mode": {name: req[name]},
             "data": {"failCommands": ["hello", "isMaster"], "appName": req["options"]["appname"],
                      **req["fault"]}}
    options = {"install": point, "off": server_faults.OFF,
               **{k: v for k, v in req.items() if k not in ("fault", name)}}
    # Only the transport companion can count skipped greetings. The native
    # setup client reads the cumulative counters without assigning a width.
    start = Ref(BASE, Kind.NONNEGATIVE)
    if concurrent:
        count = OneOf(tuple(Metric(start, i) for i in range(1, req["times"] + 1)))
        result = {k: v for k, v in step.expect.items() if k != "faults"}
        profile, rule = server_faults.PROFILE, INTERRUPT
    else:
        count = Advanced(start)
        result = Contains({k: v for k, v in step.expect.fields.items() if k not in ("skipped", "faults")})
        profile, rule = fail_points.PROFILE, POPULATION
    expect = {"install": ok(count=Bind(BASE, Kind.NONNEGATIVE)), "off": ok(count=count), "observed": result}
    control = replace(step, request=options, rules=(rule,), expect=expect)
    return replace(program, name="native-" + program.name, profile=profile, steps=(control,))


def published():
    return [compile_program(plan) for plan in pool.histories()]


def histories():
    return published() + pool_recovery.installed() + pool_logs.installed() + [pool_recovery.integration_timeout()]
