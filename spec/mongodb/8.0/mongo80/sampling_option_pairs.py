"""Command option types for sampling transitions and empty encrypted catalogs."""

from dataclasses import replace

from . import encrypted_catalog as catalog, query_analyzer as query, replica, routing
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .terms import Bind, Kind, Number, Ref, require


PREFIX = "sampling_type_"
SUITE = "sampling-option-types"
SCOPE = {catalog.COMPACT: ("compactionTokens",), query.COMMAND: ("mode", "samplesPerSecond")}


def invalid(step, key):
    require(key in SCOPE[step.command], "one listed catalog or sampling setting")
    return rejection(routing.WIRE, step.request, key, "option.sampling_type")


def empty(label):
    base = catalog.compact(label)
    control, = (s for s in base.steps if s.command == catalog.COMPACT)
    i = base.steps.index(control)
    c = catalog.Catalog("compact_" + label, list(base.steps[:i]))
    c.queue(catalog.ECOC, Bind("initialQueue", Kind.UUID, fresh=True))
    bad = invalid(control, "compactionTokens")
    c.steps.append(replace(bad, expect=replace(bad.expect, absent=bad.expect.absent + ("stats",))))
    c.queue(catalog.ECOC, Ref("initialQueue", Kind.UUID))
    c.inspect(catalog.encrypted(**catalog.STATES))
    c.empty()
    c.steps.extend(base.steps[i:])
    return replace(c.finish(), name=PREFIX + "empty")


def sampling(label, profile):
    require(profile in ("replica", replica.ROUTER), "private member or single-shard router")
    s = query.Sampling(label)
    s.configure(query.full(0.5))
    before = len(s.m.steps)
    s.configure({**query.full(5.0), "mode": "partial"})
    s.m.steps[-1] = replace(s.m.steps[-1], expect=failure(None))
    for rate in (0.0, 50.5):
        s.configure(query.full(rate))
    s.configure(query.full(5.0))
    control = s.m.steps[-1]
    s.m.steps[before:before] = [invalid(control, key) for key in SCOPE[query.COMMAND]]
    s.configure(query.full(50.0))
    s.configure(query.OFF)
    return replace(s.m.finish(), name=PREFIX + profile, profile=profile)


def independent(plan, index):
    step = plan.steps[index - 1]
    fields = step.expect.fields
    return step.command in SCOPE and (fields.get("success") is False or fields.get("ok") == Number(0))


def histories(*, driver):
    label = "type_c" if driver else "type_w"
    plans = (empty(label), sampling(label + "_member", "replica"), sampling(label + "_router", replica.ROUTER))
    for plan in plans:
        yield monitored(plan, "client.sampling_option") if driver else plan
