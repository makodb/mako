"""Separate the cumulative server entries from the observed CMAP event counts."""

from dataclasses import replace

from mongo80 import pool_events, pool_recovery
from mongo80.terms import Kind, Violation, check, same_pattern


class CounterMismatch(Violation):
    """Only the cumulative entry count failed, after the full public observation."""

    def __init__(self, counts):
        self.counts = counts
        delta = counts["end"] - counts["start"]
        super().__init__(f"pool recovery entry count {counts['start']} to {counts['end']} (delta {delta}) "
                         "failed after the event and data checks passed")


def eligible(step):
    return type(step) is pool_events.Check and step.rules in ((pool_recovery.CHECK,), (pool_recovery.LEGACY,))


def observe(plan, value, env):
    step, = plan.steps
    if not eligible(step):
        check(step.expect, value, env, "pool")
        return None
    model = (pool_recovery.integration_timeout() if step.rules == (pool_recovery.LEGACY,)
             else pool_recovery.compile_program(plan.suite.split("/")[-1], plan.index))
    if not same_pattern(plan, model):
        raise ValueError("unrecognized monitor recovery schedule")

    # Validate everything but the final cumulative value in isolation.
    # The actual verdict below always uses the entire original predicate.
    off = step.expect["off"]
    envelope = replace(off, fields={**off.fields, "count": Kind.NONNEGATIVE})
    check({**step.expect, "off": envelope}, value, dict(env), "pool")
    counts = {"history": plan.name, "start": int(value["install"]["count"]), "end": int(value["off"]["count"])}
    for name in ("waitCount", "finalCount", "finalUnknown"):
        if name in step.expect:
            counts[name] = int(value[name])
    try:
        check(step.expect, value, env, "pool")
    except Violation as exc:
        raise CounterMismatch(counts) from exc
    return counts


def validate(step, name, counts, *, mismatch):
    """Recheck all reported counts against the frozen operation and failure class."""
    fields = {"waitCount", "finalCount", "finalUnknown"}.intersection(step.expect)
    if (not eligible(step) or type(counts) is not dict or set(counts) != {"history", "start", "end", *fields}
            or counts["history"] != name or any(type(counts[k]) is not int or not 0 <= counts[k] < 2**63
                                                for k in ("start", "end", *fields))):
        raise ValueError("invalid pool recovery observation")
    try:
        for key in fields:
            check(step.expect[key], counts[key], {})
    except Violation as exc:
        raise ValueError("invalid pool clear counts") from exc
    env = {}
    check(step.expect["install"], {"ok": 1, "count": counts["start"]}, env)
    try:
        check(step.expect["off"], {"ok": 1, "count": counts["end"]}, env)
    except Violation as exc:
        if not mismatch:
            raise ValueError("failed server count on successful recovery") from exc
    else:
        if mismatch:
            raise ValueError("server count met the recovery requirement")


def summarize(samples, observed):
    expected = {name: step for name, _, step in observed if eligible(step)}
    if type(samples) is not list or len(expected) != len(samples):
        raise ValueError("missing or extra pool recovery observations")
    for counts in samples:
        if type(counts) is not dict or type(counts.get("history")) is not str:
            raise ValueError("invalid pool recovery observation")
        name = counts["history"]
        if name not in expected:
            raise ValueError("unexpected or duplicate pool recovery observation")
        validate(expected.pop(name), name, counts, mismatch=False)
    return sorted(samples, key=lambda counts: counts["history"])
