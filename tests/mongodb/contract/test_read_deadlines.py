"""Check one budget across multiple attempts and a separately replayable interpretation."""

import unittest

import read_deadline_target as target
from mongo80 import read_deadlines as model
from mongo80.terms import Violation, check


class ReadDeadlineTests(unittest.TestCase):
    def test_two_delays_reduce_a_single_wire_budget(self):
        plan = model.history("find", "again")
        req = plan.steps[0].request
        self.assertEqual(req["install"]["mode"], {"times": 2})
        self.assertEqual(req["install"]["data"]["errorCode"], 89)
        self.assertTrue(target.within_budget(req, [2999, 2919, 2839]))
        for values in ([2999, 3000, 3000], [3001, 2919, 2839], [2999, 2919, 0], [2999, None], []):
            self.assertFalse(target.within_budget(req, values))
        req = model.history("find", "baseline").steps[0].request
        self.assertNotIn("timeoutMS", req["options"])
        self.assertFalse(target.within_budget(req, [None, 2999]))

    def test_delayed_database_listing_controls_change_only_socket_and_retry_options(self):
        for method in ("databases", "names"):
            for mode, control in (("infinite", "socket"), ("no_retry", "socket_once")):
                trial, other = (model.history(method, m).steps[0] for m in (mode, control))
                self.assertEqual(trial.request, {**other.request, "options": {**other.request["options"],
                                                                               "timeoutMS": 0}})
                self.assertEqual(trial.review.expect, other.expect)
                self.assertIsNotNone(trial.review)
            self.assertNotIn("socketTimeoutMS", model.history(method, "zero").steps[0].request["options"])

    def test_cannot_credit_a_retry_on_the_zero_limit_rule(self):
        plan = model.history("names", "infinite")
        step = plan.steps[0]
        sample = {"attempts": 2, "errors": [None], "maxTimeMS": [None, None], "faults": 1, "elapsedUS": 106000,
                  "valid": True, "equivalent": True, "result": "ok", "budgetValid": True}
        with self.assertRaises(Violation):
            check(step.expect, sample, {})
        rows = [{"history": plan.name, "sample": sample}]
        public = [{"history": plan.name, "matched": True}]
        target.summarize(rows, [plan], [], public)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [(plan.name, 1, "listDatabases")], public)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], [])
        sample["maxTimeMS"][0] = 100
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [], public)

    def test_unregistered_delays_rejected_before_start(self):
        req = model.history("indexes", "again").steps[0].request
        with self.assertRaises(ValueError):
            target.observe(1234, dict(req, options={"timeoutMS": 400}))
