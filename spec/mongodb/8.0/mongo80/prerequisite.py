"""Typed programs for documented environments outside the Community runner.

No named program here has an implicit, simulated or empty passing run.
A prerequisite is checked before the first public operation. Every
subsequent observation, including file events, must be supplied.
"""

from dataclasses import dataclass

from .terms import Step, check, require, resolve, same_pattern


@dataclass(frozen=True)
class Observation:
    """A deployment event or observation outside a command reply."""
    rules: tuple[str, ...]
    source: str
    request: dict
    expect: object


@dataclass(frozen=True)
class Program:
    name: str
    prerequisite: str
    steps: tuple[Step | Observation, ...]


def check_trace(plan, records):
    """Match the exact operation stream as well as the observed transitions.

    Each item is (source, action, observation). An event projection must
    be from the specified source and cover the entire indicated interval.
    The caller owns deployment, authentication and collection of evidence.
    This predicate cannot establish provenance of the supplied trace.
    """
    require(type(records) in (list, tuple) and len(records) == len(plan.steps), "complete trace")
    bindings = {}
    for i, (step, record) in enumerate(zip(plan.steps, records), 1):
        source = "OP_MSG" if type(step) is Step else step.source
        require(type(record) in (list, tuple) and len(record) == 3 and record[0] == source,
                f"expected source {source} at {i}")
        action = resolve(step.request, bindings)
        require(same_pattern(record[1], action), f"unexpected action at {i}")
        check(step.expect, record[2], bindings, f"observation[{i}]")
