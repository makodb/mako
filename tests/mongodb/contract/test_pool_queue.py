"""Reconcile the checkout timeline with successful commands and queue timeouts."""

import unittest

import queue_target as target
from mongo80 import pool_queue as model
from mongo80.terms import Unsupported, Violation, check


def observation(blocked):
    workers = [0] if blocked else [0, 1]
    return {"arrivals": [0, 1], "service": workers, "returns": workers,
            "outcomes": ["ok", "timeout" if blocked else "ok"], "addresses": True,
            "orderedLaunch": True, "oneConnection": True, "expiredWhileHeld": True,
            "traces": [model.SUCCESS, model.EXPIRED if blocked else model.SUCCESS],
            "budgets": [None, None], "waitUS": [185000 if blocked else 532000], "heldUS": 530000}


class PoolQueue(unittest.TestCase):
    def test_order_survives_expired_middle_and_edge_requests(self):
        for mode, misses in (("fifo", ()), ("middle", (3,)), ("edges", (1, 5))):
            step = model.history(mode).steps[0]
            expected = [i for i in range(6) if i not in misses]
            fields = step.expect.fields
            self.assertEqual(fields["service"], expected)
            self.assertEqual(fields["returns"], expected)
            self.assertEqual(fields["arrivals"], list(range(6)))
            for i in misses:
                self.assertEqual(fields["traces"][i], ["start", "timeout"])
            sample = {**fields, "heldUS": 530000, "waitUS": [200000] * 5, "budgets": [None] * 6}
            target.validate(step, sample, False)
            check(step.expect, sample, {})
            for wrong in ({"service": expected[::-1]}, {"oneConnection": False}, {"expiredWhileHeld": False}):
                with self.assertRaises(Violation):
                    check(step.expect, {**sample, **wrong}, {})

    def test_remaining_time_and_no_new_command_on_timeout(self):
        long = model.history("long").steps[0]
        delayed = {**observation(False), "budgets": [None, 1568]}
        check(long.expect, delayed, {})
        with self.assertRaises(Violation):
            check(long.expect, {**delayed, "budgets": [None, 2099]}, {})
        spent = model.history("spent").steps[0]
        self.assertEqual(spent.request["spentMS"], 370)
        check(spent.expect, observation(True), {})
        with self.assertRaises(Violation):
            check(spent.expect, {**observation(True), "waitUS": [600000]}, {})

    def test_zero_and_legacy_share_a_control_only(self):
        plan = model.history("zero")
        step = plan.steps[0]
        legacy = model.history("legacy").steps[0]
        self.assertEqual(step.request, {**legacy.request, "options": {**legacy.request["options"], "timeoutMS": 0}})
        self.assertEqual(step.review.expect, legacy.expect)
        check(step.expect, observation(False), {})
        with self.assertRaises(Violation):
            check(step.expect, observation(True), {})
        row = {"history": plan.name, "sample": observation(True)}
        secondary = [{"history": plan.name, "matched": True}]
        target.summarize([row], [plan], [], secondary)
        for rows in ([], [row, row], [{**row, "sample": {**observation(True), "service": [0, 1]}}]):
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], [], secondary)
        with self.assertRaises(ValueError):
            target.summarize([row], [plan], [], [])

    def test_registered_workers_only(self):
        with self.assertRaises(Unsupported):
            model.history("custom")
        with self.assertRaises(ValueError):
            target.observe((1,), {**model.history("legacy").steps[0].request, "limits": [1] * 8})
