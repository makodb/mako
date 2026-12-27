"""Bounded trace facts for report replay. Raw commands, attributes and trace IDs stay in memory."""

from mongo80 import trace_cursors, trace_errors, trace_fields, trace_prose
from mongo80.terms import Contains, same_pattern
import deadline_samples


SUITES = (trace_fields.SUITE, trace_errors.SUITE, trace_cursors.SUITE, trace_prose.SUITE)
OTHER = "<different>"
LABELS = {"ok", "failed", "selection", "server", "network", "other", "2", "91", "INTERNAL", "CLIENT",
          "mongodb", "tcp", "unix", "127.0.0.1", trace_prose.DB, trace_prose.COLLECTION, trace_fields.LABEL,
          "find", "insert", "getMore", "killCursors", "commitTransaction", "updateUser", "operation",
          "attempt1", "attempt2", "unrelated", "waiting", "Server selection failed", "Checkout failed",
          "find-started", "find-succeeded", "find-failed", "insert-started", "insert-succeeded",
          *trace_prose.INSERT_LOGS}


def safe(value):
    if value is None or type(value) is bool or type(value) is int and 0 <= value <= 100:
        return value
    if type(value) is str and value in LABELS:
        return value
    if type(value) is list and len(value) <= 32:
        return [safe(v) for v in value]
    # The only stored document in the fixed insert programs.
    if type(value) is dict and set(value) == {"_id"} and type(value["_id"]) is int and value["_id"] == 1:
        return {"_id": 1}
    return OTHER


def project(pattern, value):
    """Keep declared observations. Distinguish missing fields, nulls and mismatched values."""
    if type(pattern) is Contains:
        if pattern.absent or pattern.payload_beyond or pattern.conflict_groups:
            raise ValueError("unsupported trace assertion")
        if type(value) is not dict:
            return OTHER
        return {k: project(pattern.fields[k], v) for k, v in value.items() if k in pattern.fields}
    # A replacement marker may never satisfy a literal or weaken a predicate.
    if not same_pattern(pattern, safe(pattern)) or has_marker(pattern):
        raise ValueError("unregistered trace literal")
    return safe(value)


def has_marker(value):
    return value == OTHER or type(value) is list and any(has_marker(v) for v in value)


def validate(step, sample, compared):
    if (compared or type(sample) is not dict or not same_pattern(sample, project(step.expect, sample))):
        raise ValueError("unexpected tracing facts")


def summarize(records, tasks, observed):
    names = {p.name: p.suite for p in tasks if getattr(p, "suite", None) in SUITES}
    if (len(records) != len(names) or any(type(r) is not dict or type(r.get("history")) is not str
                                         or r["history"] not in names for r in records)):
        raise ValueError("incomplete tracing facts")
    for suite in SUITES:
        group = [r for r in records if names[r["history"]] == suite]
        deadline_samples.compare(group, tasks, observed, [], suite, validate)
    return records
