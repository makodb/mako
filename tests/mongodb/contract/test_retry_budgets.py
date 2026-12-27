"""Account for repeated failures using the same timeout, write identity and final state."""

import unittest

import retry_budget_target as target
from mongo80 import retry_budget as model
from mongo80.terms import Unsupported, Violation, check


def sample():
    return {"attempts": 5, "faults": 5, "maxTimeMS": [499, 389, 277, 167, 56], "timedOut": True,
            "result": "timeout", "errors": [6, 6, 6, 6, None], "equivalent": True, "budgetValid": True,
            "exhaustion": True, "identity": True, "correctData": True, "elapsedUS": 501100}


class RetryDeadlines(unittest.TestCase):
    def test_exhaustion_requires_a_timeout_and_every_previous_transient_error(self):
        for command in ("find", "insert"):
            plan = model.history(command, "timeout")
            req = plan.steps[0].request
            self.assertTrue(target.exhausted(req, sample()))
            for change in ({"faults": 4}, {"timedOut": False}, {"errors": [6, 6, 2, 6, None]},
                           {"maxTimeMS": [499, 389, 277, 167, 165]}, {"errors": [6]*4 + [2]}):
                self.assertFalse(target.exhausted(req, {**sample(), **change}))
            for values in ([499, 405], [300, 200], [499, 389, 0], [None], [501]):
                self.assertFalse(target.budgets(req, values))
            self.assertTrue(target.budgets(req, sample()["maxTimeMS"]))

    def test_duplicate_and_disabled_do_not_count_as_success(self):
        stop = model.history("insert", "duplicate").steps[0]
        expected = {"attempts": 4, "faults": 3, "maxTimeMS": [2999, 2889, 2779, 2669], "timedOut": False,
                    "result": "duplicate", "errors": [6]*3, "equivalent": True, "budgetValid": True,
                    "exhaustion": False, "identity": True, "correctData": True, "elapsedUS": 331000}
        check(stop.expect, expected, {})
        for wrong in ({"identity": False}, {"correctData": False}, {"attempts": 5}, {"result": "ok"}):
            with self.assertRaises(Violation):
                check(stop.expect, {**expected, **wrong}, {})
        for mode in ("disabled", "success", "zero", "timeout"):
            with self.assertRaises(Violation):
                check(model.history("insert", mode).steps[0].expect, expected, {})
        with self.assertRaises(Unsupported):
            model.history("find", "duplicate")

    def test_replay_recomputes_timing_and_cross_checks_outcome(self):
        plan = model.history("insert", "timeout")
        row = {"history": plan.name, "sample": sample()}
        passed = {(plan.name, 1, "insert")}
        self.assertEqual(target.summarize([row], [plan], passed), [row])
        for wrong in ({"result": "retryable"}, {"equivalent": False}, {"faults": 4}, {"identity": 1},
                      {"maxTimeMS": [499]*5}, {"errors": [6]*6}, {"budgetValid": False}):
            with self.assertRaises(ValueError):
                target.summarize([{**row, "sample": {**sample(), **wrong}}], [plan], passed)
        for rows in ([], [row, row], [row]):
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], set())
        with self.assertRaises(ValueError):
            target.observe((0,), plan.steps[0].request)
