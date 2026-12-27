"""The blocked snapshot is independent evidence for each phase."""

import json
import unittest

from mongo80 import selection_waiters as model
from mongo80.terms import Unsupported, Violation, check
import waiter_target as target


class Waiters(unittest.TestCase):
    def setUp(self):
        self.plan = model.history(4)
        self.step, = self.plan.steps
        self.sample = json.loads(json.dumps(self.step.expect, sort_keys=True))

    def test_admit_same_workers(self):
        row = {"history": self.plan.name, "sample": self.sample}
        target.summarize([row], [self.plan], [(self.plan.name, 0, None)])
        with self.assertRaises(ValueError):
            target.summarize([], [self.plan], [])
        for phase in model.PHASES:
            self.assertEqual(len(self.sample[phase]["blocked"]), self.step.request["workers"])
        for workers in (True, 0, 9, 13):
            with self.assertRaises(Unsupported):
                model.history(workers)

    def test_early_finish_and_lost_checkout(self):
        for side in model.PHASES:
            part = self.sample[side]
            part["stillHeld"] = False
            with self.assertRaises(Violation):
                check(self.step.expect, self.sample, {})
            part["stillHeld"] = True
            part["blocked"][0].append("in")
            with self.assertRaises(ValueError):
                target.validate(self.step, self.sample, False)
            part["blocked"][0].pop()

    def test_reject_wrong_counts_and_setup(self):
        self.sample["checkout"]["outcomes"].pop()
        with self.assertRaises(ValueError):
            target.validate(self.step, self.sample, False)
        with self.assertRaises(ValueError):
            target.observe((13,), dict(self.step.request, holdMS=0))
        with self.assertRaises(ValueError):
            target.observe((True,), self.step.request)
