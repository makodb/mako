"""Pre-dispatch errors are independent of the application write outcome."""

import unittest

from mongo80 import prewrite_labels as model
from mongo80.terms import Unsupported, Violation, check
import prewrite_target as target


def sample():
    return {"outcome": "cleared", "label": True, "checkout": ["start", "connectionError"], "lost": 1,
            "overload": False, "retryable": False, "message": False, "cleared": 1, "blocked": True,
            "commands": 0, "holderFailed": True, "stored": [], "waiting": True, "numbered": False}


class Prewrite(unittest.TestCase):
    def test_retry_label_independent_of_diagnostic(self):
        plan = model.history("queue", "unavailable")
        row = {"history": plan.name, "sample": sample()}
        checks = [{"history": plan.name, "matched": False}]
        target.summarize([row], [plan], [(plan.name, 0, None)], checks)
        row["sample"]["message"] = True
        with self.assertRaises(ValueError):
            target.summarize([row], [plan], [(plan.name, 0, None)], checks)
        for k in ("waiting", "label", "holderFailed", "blocked"):
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, dict(sample(), **{k: False}), {})

    def test_exhausted_handshakes(self):
        step, = model.history("connect", "unavailable").steps
        trace = ["start", "connectionError"] * 3
        row = dict(sample(), outcome="network", checkout=trace, lost=3, cleared=0, waiting=False,
                   holderFailed=False, blocked=False, retryable=True, overload=True)
        check(step.expect, row, {})
        for change in ({"commands": 1}, {"checkout": trace[:4]}, {"overload": False},
                       {"retryable": False}, {"cleared": 1}, {"label": False}):
            with self.assertRaises(Violation):
                check(step.expect, dict(row, **change), {})

    def test_successful_recovery_requires_one_write(self):
        for fault in model.CASES:
            step, = model.history(fault, "recover").steps
            fields = step.expect.fields
            self.assertEqual(fields["stored"], [1])
            self.assertEqual(fields["commands"], 1)
            self.assertTrue(fields["numbered"])
            self.assertFalse(fields["label"])
            self.assertFalse(model.history(fault, "disabled").steps[0].expect.fields["label"])

    def test_corrupted_observations_and_requests(self):
        step, = model.history("queue", "unavailable").steps
        for patch in ({"cleared": 0}, {"lost": True}, {"numbered": 0}, {"outcome": "ok"},
                      {"checkout": [True]}, {"stored": [False]}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(sample(), **patch), True)
        with self.assertRaises(ValueError):
            target.observe((38,), dict(step.request, recover=True, extra=True))
        with self.assertRaises(Unsupported):
            model.history("missing", "recover")
