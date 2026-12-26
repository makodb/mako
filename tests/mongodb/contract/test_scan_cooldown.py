"""Check cooldown timing, endpoint selection and trace validation."""

import json
import unittest

from mongo80 import scan_cooldown as model
from mongo80.terms import Unsupported, Violation, check
import cooldown_target as target


def snapshot():
    return {"replies": [True] * 4, "monitored": [1] * 4, "pings": [1] * 4,
            "greetings": [1, 1, 1, 2], "reconnectUS": 5351000,
            "atUS": [0, 900100, 4200100, 5350100], "otherGreetings": [1, 2, 3, 4], "peers": [1, 1, 1, 0]}


class ScanCooldown(unittest.TestCase):
    def setUp(self):
        self.plan = model.history("pair")
        self.step, = self.plan.steps

    def test_each_router_scanned_when_eligible(self):
        for peer in (0, 1):
            sample = snapshot()
            sample["peers"][-1] = peer
            row = {"history": self.plan.name, "sample": json.loads(json.dumps(sample, sort_keys=True))}
            target.summarize([row], [self.plan], [(self.plan.name, 0, None)])
        with self.assertRaises(ValueError):
            target.summarize([], [self.plan], [])

    def test_continuous_selection(self):
        step, = model.history("auto").steps
        sample = {"replies": [True], "pings": [1], "monitored": [1], "greetings": [2],
                  "reconnectUS": 5000000, "atUS": [0], "otherGreetings": [0], "peers": [0]}
        check(step.expect, sample, {})
        for us in (4999999, 6400001, None):
            with self.assertRaises(Violation):
                check(step.expect, dict(sample, reconnectUS=us), {})

    def test_cooldown_survives_unknown_option(self):
        original, changed = [model.history(m).steps[0] for m in ("rescan", "option")]
        self.assertNotIn("cooldownMS", original.request["options"])
        self.assertEqual(changed.request["options"]["cooldownMS"], 1)
        self.assertEqual(original.expect, changed.expect)

    def test_early_recovery_or_missing_scans(self):
        for update in ({"greetings": [1, 2, 3, 4]}, {"otherGreetings": [1, 1, 1, 1]},
                       {"peers": [1, 0, 1, 1]}, {"monitored": [1, 0, 1, 1]}, {"atUS": [0, 1, 2, 3]}):
            with self.assertRaises(Violation):
                check(self.step.expect, dict(snapshot(), **update), {})

    def test_inconsistent_traces_or_setup(self):
        for update in ({"greetings": [1, 2, 1, 2]}, {"reconnectUS": None}, {"peers": [1, True, 1, 1]},
                       {"pings": [1, 0, 1, 1]}, {"otherGreetings": []}, {"replies": [True, 1, True, True]}):
            with self.assertRaises(ValueError):
                target.validate(self.step, dict(snapshot(), **update), False)
        for ports in ((12,), (12, 12), (2, False)):
            with self.assertRaises(ValueError):
                target.observe(ports, self.plan, None)
        with self.assertRaises(Unsupported):
            model.history("three")
