"""Audit measured deadline outcomes against the two independent source predicates."""

from mongo80.client import ComparedCall
from mongo80.terms import Violation, check
import wire


def compare(records, tasks, observed, published, suite, validate):
    plans = {p.name: p.steps[0] for p in tasks if getattr(p, "suite", None) == suite}
    passed = {name for name, _, _ in observed if name in plans}
    secondary = {r["history"]: r["matched"] for r in published if r["history"] in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected deadline observation")
        name, sample = row["history"], row["sample"]
        step = plans[name]
        seen.add(name)
        compared = type(step) is ComparedCall
        validate(step, sample, compared)
        if compared and secondary.get(name) is not wire.comparison(step.review, sample):
            raise ValueError("wrong independent deadline comparison")
        try:
            check(step.expect, sample, {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("deadline disagrees with verdict")
    if (passed | secondary.keys()) - seen:
        raise ValueError("missing deadline sample")
    return records
