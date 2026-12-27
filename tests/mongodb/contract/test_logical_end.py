"""Logical session disposal is distinct from destroying a C handle."""

import unittest

import logical_end_target as target
from mongo80 import logical_end as model
from mongo80.terms import Unsupported, Violation, check


def example():
    return {"owner": True, "before": True, "ended": [True, True, True], "read": "ended", "write": "ended",
            "identity": True, "distinct": True, "outside": True, "visible": False, "faults": 1, "errors": [2],
            "events": ["before.insert", "first.abortTransaction", "a.find", "b.find", "again.find"]}


class LogicalEnd(unittest.TestCase):
    def test_first_end_can_abort_once_but_later_ends_have_no_commands(self):
        for driver in ("python", "node"):
            plan = model.history(driver, "abort_error")
            step = plan.steps[0]
            self.assertEqual(step.request["install"]["data"]["failCommands"], ["abortTransaction"])
            value = example()
            check(step.expect, value, {})
            for wrong in ({"errors": []}, {"faults": 0}, {"distinct": False}, {"read": "other"},
                          {"write": "accepted"}, {"visible": True}, {"ended": [True, False, True]},
                          {"events": value["events"] + ["second.abortTransaction"]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**value, **wrong}, {})

    def test_state_controls_and_driver_agreement_are_explicit(self):
        for mode in model.STATES:
            a, b = (model.history(d, mode).steps[0] for d in ("python", "node"))
            self.assertEqual(a.expect, b.expect)
            self.assertEqual(a.request, {**b.request, "observer": "python"})
            self.assertEqual(a.expect.fields["visible"], mode == "commit")
            self.assertEqual("first.abortTransaction" in a.expect.fields["events"], mode in ("active", "abort_error"))
            self.assertEqual("install" in a.request, mode == "abort_error")
        with self.assertRaises(Unsupported):
            model.history("c", "active")
        with self.assertRaises(ValueError):
            target.observe((0,), model.history("node", "active").steps[0].request, None)

    def test_replay_checks_every_terminal_and_identity_flag(self):
        plan = model.history("node", "abort_error")
        row = {"history": plan.name, "sample": example()}
        passed = {(plan.name, 1, "find")}
        target.summarize([row], [plan], passed)
        for change in ({"identity": False}, {"faults": True}, {"errors": [False]},
                       {"events": ["unknown.find"]}, {"ended": [True, 1, True]}, {"extra": 0}):
            with self.assertRaises(ValueError):
                target.summarize([{**row, "sample": {**example(), **change}}], [plan], passed)
        with self.assertRaises(ValueError):
            target.summarize([], [plan], [])
