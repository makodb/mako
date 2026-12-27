"""Segment boundaries, unsent work and connection recovery are independent observations."""

import sys
import unittest

from mongo80 import socket_deadlines as model
from mongo80.terms import Violation, check
import socket_budget_target as target


def example():
    return {"pool": [["out", 1, "primary"], ["in", 1, "primary"], ["close", 1, "primary"],
                     ["out", 2, "control"], ["in", 2, "control"]],
            "result": "timeout", "elapsedMS": 285, "invalid": False, "recovered": True,
            "readReturns": 2, "pausedMS": 0, "send": [[0, 285]], "recv": [[0, 284], [116, 168], [232, 52]],
            "order": [[5, 2], [6, 3]]}


class SocketDeadline(unittest.TestCase):
    def test_intact_frame_and_total_deadline(self):
        packet = bytes(range(84))
        parts = list(target.split(packet, [4, 12, 8]))
        self.assertEqual(list(map(len, parts)), [4, 12, 8, 60])
        self.assertEqual(b"".join(parts), packet)
        for lengths in ([0], [4, 80], [-1]):
            with self.assertRaises(Violation):
                list(target.split(packet, lengths))
        self.assertTrue(target.within(285, [[0, 284], [116, 168], [232, 52]]))
        for bad in ([[0, 0]], [[0, None]], [[0, 285], [115, 285]], [[286, 1]]):
            self.assertFalse(target.within(285, bad))

    def test_socket_failure_needs_checkin_closure_and_a_fresh_channel(self):
        plan = model.history("parts")
        step = plan.steps[0]
        data = example()
        value = {**data, **target.derive(step.request, data)}
        check(step.expect, value, {})
        target.summarize([{"history": plan.name, "sample": value}], [plan], {(plan.name, 1, "find")})
        for change in ({"readReturns": 4}, {"serverReads": 0}, {"order": [[5, 2], [6, 2]]},
                       {"readBudget": False}, {"reads": True}):
            with self.assertRaises(ValueError):
                target.validate(step, {**value, **change}, False)
        for key in ("returned", "closed", "recovered", "fresh"):
            with self.assertRaises(Violation):
                check(step.expect, {**value, key: False}, {})

    def test_unsent_work_cannot_be_credited_for_a_partial_response(self):
        req = model.history("encoder").steps[0]
        data = {**example(), "pool": [["out", 1, "primary"], ["in", 1, "primary"],
                                      ["out", 1, "control"], ["in", 1, "control"]],
                "order": [[6, 2]], "send": [], "recv": [], "readReturns": 0, "pausedMS": 460, "elapsedMS": 461}
        sample = {**data, **target.derive(req.request, data)}
        check(req.expect, sample, {})
        for key in ("serverReads", "writes", "reads"):
            with self.assertRaises(Violation):
                check(req.expect, {**sample, key: 1}, {})

    def test_register_exactly_the_profiled_boundaries(self):
        previous = sys.getprofile()
        with self.assertRaises(ValueError):
            with target.profile(("127.0.0.1", 1), "written", {}):
                raise ValueError()
        self.assertIs(sys.getprofile(), previous)
        with self.assertRaises(ValueError):
            target.observe((1,), {**model.history("none").steps[0].request, "delays": [9999]})
