"""The release ceiling is narrower than a nonnegative safeInt64 declaration."""

from dataclasses import replace
import unittest

import contract
import ledger
import run
from mongo80 import fields
from mongo80.decimal128 import parse
from mongo80 import stable_client, time_ceiling as model
from mongo80.terms import Long, Number, same_pattern


class TimeCeiling(unittest.TestCase):
    def test_refine_only_the_numeric_shape_and_keep_wide_values_in_range_tests(self):
        label = "non-negative integral number"
        for value in (Long(1 << 32), -0.0, parse("-0.0"), parse("1.00"), parse("2e3")):
            self.assertTrue(fields.compatible(label, value))
        for value in (True, 0.1, -1, float("inf"), parse("0.1"), parse("-2"), parse("NaN"), parse("Infinity")):
            self.assertFalse(fields.compatible(label, value))
        self.assertFalse(fields.compatible("non-negative integer", 1.0))
        count, _ = ledger.options([model.history("find", False)])
        self.assertEqual(count["invalidOccurrences"], 10)

    def test_zero_limit_and_neighbor_tags_are_distinct(self):
        values = list(model.samples())
        self.assertEqual([v for v, key in values if key == "allowed"][:3], [0, Long(0), 0.0])
        high = [v for v, key in values if key == "wide"]
        self.assertEqual(len(high), 9)
        self.assertEqual(high[0], Long(2147483648))
        self.assertIs(type(high[1]), float)
        self.assertEqual(high[3], Long(2147491840))
        self.assertNotIn(int, map(type, high))

    def test_independent_prediction_uses_one_reply_only(self):
        for server, client in zip(model.histories(driver=False), stable_client.ordinary(model.histories(driver=True))):
            self.assertEqual(len(server.steps), 29)
            count = 0
            for wire, call in zip(server.steps[1:-1], client.steps[1:-1]):
                self.assertTrue(same_pattern(wire.request["maxTimeMS"], call.request["command"]["maxTimeMS"]))
                self.assertEqual(call.expect.fields["success"], "option.time_allowed" in wire.rules)
                if wire.command == "ping" and wire.expect.fields["ok"] == Number(0):
                    self.assertEqual(wire.expect.fields["code"], 2)
                if not wire.review:
                    continue
                count += 1
                self.assertTrue(contract.independent_review(wire))
                self.assertTrue(contract.independent_review(call))
                self.assertIn("option.time_wide", wire.rules)
                self.assertEqual(wire.review.expect.fields["ok"], Number(1))
                self.assertTrue(call.review.expect.fields["success"])
                self.assertFalse(call.expect.fields["success"])
            self.assertEqual(count, 9)

    def test_no_readback_after_failed_setup_or_changed_schedule(self):
        plan = model.history("find", False)
        self.assertFalse(run.independent_tail(plan, 1))
        self.assertTrue(run.independent_tail(plan, 2))
        self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 2))
