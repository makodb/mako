"""Observe RetryableWriteError on a failed connection or a checkout behind a pool clear."""

from . import server_faults
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "prewrite-labels"
CASES = ("connect", "queue")
POLICIES = ("disabled", "unavailable", "recover")
DB, COLL = "prewrite", "workers"


def history(fault, policy):
    require(fault in CASES and policy in POLICIES, "known pre-write schedule")
    enabled, recover = policy != "disabled", policy == "recover"
    req = {"database": DB, "collection": COLL, "document": {"_id": 1},
           "options": {"retryWrites": enabled, "retryReads": False, "maxPoolSize": 1,
                       "serverSelectionTimeoutMS": 1600, "serverMonitoringMode": "poll",
                       "heartbeatFrequencyMS": 30000, "connectTimeoutMS": 6000},
           "fault": fault, "recover": recover}
    outcome = "ok" if recover else "cleared" if fault == "queue" else "network"
    attempts = 3 if fault == "connect" and policy == "unavailable" else 1
    fields = {"outcome": outcome, "label": enabled and not recover,
              "commands": int(recover), "stored": [1] if recover else [], "lost": attempts,
              "holderFailed": fault == "queue", "waiting": fault == "queue",
              "checkout": ["start", "connectionError"] * attempts + (["start", "out", "in"] if recover else [])}
    fields["cleared"] = int(fault == "queue")
    if fault == "queue" and policy == "unavailable":
        fields["blocked"] = True
    if not recover:
        fields["overload"] = fields["retryable"] = fault == "connect"
    if recover:
        fields["numbered"] = True
    name = "prewrite_" + fault + "_" + policy
    step = Check("insert", req, ("client." + name,), Contains(fields))
    if fault == "queue" and not recover:
        # Test the CMAP wording independently of the label and the observed pool state.
        step = ComparedCall.alongside(Call(step.rules, "insert", req, step.expect),
                                      "client." + name + "_message", Contains(dict(fields, message=True)))
    return Program(name, (step,), server_faults.PROFILE, SUITE, 0)


def histories():
    return [history(f, p) for f in CASES for p in POLICIES]
