"""Enforce transaction identity, deadline use and readback in session observations."""

from copy import deepcopy
import unittest

import session_budget_target as target
from mongo80 import budget_sessions as model
from mongo80.terms import Unsupported, Violation, check


def example():
    return {"events": ["insert", "outside", "find", "commitTransaction"], "session": True,
            "transaction": True, "callbacks": 1, "inserted": True, "ended": True,
            "result": "ok", "maxTimeMS": [5495, 1348, 5082, 5080], "isolated": True,
            "confirmed": True, "visible": True, "pausedUS": 400500, "consumedMS": 415, "differenceMS": 415}


class SessionBudgets(unittest.TestCase):
    def test_registered_inputs_and_ports(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 21)
        for port, req in [((False,), plans[0].steps[0].request), ((1234,), {}),
                          ((1, 2), plans[0].steps[0].request)]:
            with self.assertRaises(ValueError):
                target.observe(port, req, object())
        with self.assertRaises(Unsupported):
            model.history("abort", "client", 0)
        with self.assertRaises(Unsupported):
            model.history("callback", "operation", False)

    def test_callback_propagation_and_isolation(self):
        step = model.history("callback", "session").steps[0]
        check(step.expect, example(), {})
        for wrong in ({"session": False}, {"transaction": False}, {"isolated": False}, {"visible": False},
                      {"confirmed": False}, {"consumedMS": 80}, {"callbacks": 2}, {"maxTimeMS": [5500]*4},
                      {"maxTimeMS": [5498, 1300, 5498, 5080]}, {"events": ["insert", "abortTransaction"]}):
            with self.assertRaises(Violation):
                check(step.expect, {**example(), **wrong}, {})

    def test_explicit_zero_in_callback_and_refreshed_abort(self):
        step = model.history("callback", "operation", 0).steps[0]
        self.assertEqual(step.request["overrideMS"], 0)
        sample = dict(example(), events=["insert", "outside", "abortTransaction"],
                      result="validation", visible=False, maxTimeMS=[3395, 1345, 3397],
                      consumedMS=-2, differenceMS=2)
        del sample["confirmed"]
        target.validate(step, sample, False)
        check(step.expect, sample, {})
        for wrong in ({"result": "server"}, {"result": "timeout"}, {"visible": True},
                      {"maxTimeMS": [3395, 1345, 2900], "consumedMS": 495, "differenceMS": 495}):
            with self.assertRaises(Violation):
                check(step.expect, {**sample, **wrong}, {})

    def test_replay_checks_the_difference_and_verdict(self):
        plan = model.history("callback", "session")
        row = {"history": plan.name, "sample": example()}
        passed = {(plan.name, 1, 1)}
        self.assertEqual(target.summarize([row], [plan], passed), [row])
        for change in ({"consumedMS": 0}, {"differenceMS": False}, {"maxTimeMS": [True]},
                       {"events": []}, {"callbacks": True}, {"isolated": False}, {"session": 1}):
            edited = deepcopy(row)
            edited["sample"].update(change)
            with self.assertRaises(ValueError):
                target.summarize([edited], [plan], passed)
        for rows in ([], [row, row], [row]):
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], set())
