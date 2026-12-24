"""Physical key patterns, one candidate index and a full-population analysis."""

from dataclasses import replace

from . import analysis_command as analysis, shard_analysis
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Long, Step


PREFIX = "candidate_keys_"
SUITE = "candidate-keys"


def invalid():
    yield {}
    for order in (-1, -1.0, "1", "hash"):
        yield {"code": order}
    for path in ("", ".", "$", "$a", "$**", "$id", "$db", "$ref"):
        yield {path: 1}
    for order in (-1, "1"):
        yield {"code": 1, "b": order}
    for path in ("b.", "", "$", "$b", "$**"):
        yield {"code": 1, path: 1.0}
    yield {"a.b": -1}
    yield {"a": {"b": 1}}
    for path in ("a.b.", "a.b..", "a..b"):
        yield {path: 1}
    yield {"a": 1, "a.b.": 1.0}
    yield {"a": {"b": 1}, "c.d": 1.0}
    for path in ("a.$", "a.$b", "a.$**"):
        yield {path: 1}


def independent(plan, index):
    return index > 2


def histories(*, driver):
    side = "ck_" if driver else "wk_"
    m = shard_analysis.fixture("repeated", "replica", prefix=side)
    ns = m.database + "." + m.collection
    ctrl = analysis.command(ns, "code", list(m.state.data.values()), sampleRate=1.0, readWriteDistribution=False)
    rejection = failure(None)
    rejection = replace(rejection, absent=(*rejection.absent, *analysis.OUTPUT))
    for doc in invalid():
        bad = {**ctrl.request, "key": doc}
        m.steps.append(Step((*WIRE, "analysis.key_form"), bad, rejection))
    for value in (1, Long(1), 1.0):
        req = {**ctrl.request, "key": {"code": value}}
        m.steps.append(replace(ctrl, rules=(*ctrl.rules, "analysis.key_order"), request=req))
    analysis.readback(m)
    plan = replace(m.finish(), name=PREFIX + "pattern")
    yield monitored(plan, "client.candidate_keys") if driver else plan
