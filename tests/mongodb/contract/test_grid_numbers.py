"""Existing GridFS file numbers, read-only downloads and normalization."""

from collections import Counter
import unittest

import contract
from mongo80 import grid_numbers as numbers
from mongo80.terms import Decimal128, Long, Unsupported, Violation, check, same_pattern


def calls(plan, suffix):
    return [s for s in plan.steps if s.request["api"] == "mongoc_" + suffix]


class NumericGridFiles(unittest.TestCase):
    def test_grid(self):
        plans = numbers.histories()
        self.assertEqual(len({p.name for p in plans}), 48)
        used = {k for p in plans for step in p.steps for k in step.rules}
        alternatives = Counter(s.review.rule for p in plans for s in p.steps if getattr(s, "review", None))
        self.assertEqual(alternatives, {"client.grid_other_size": 36, "client.grid_other_length": 2})
        used.update(alternatives)
        rules = contract.rulebook()
        contract.validate(plans, {k: rules[k] for k in used}, "client")

    def test_old_numbers_and_unknown_metadata(self):
        self.assertEqual([type(numbers.number(3, w)) for w in numbers.WIDTHS], [int, Long, float, Decimal128])
        for bad in (True, 1.0, -1, 8):
            with self.assertRaises(Unsupported):
                numbers.number(bad, "double")
        plan = numbers.program(7, "decimal", "long")
        before, after, normalized = [call.expect.fields["rows"][0] for call in calls(plan, "gridfs_bucket_find")]
        self.assertTrue(same_pattern(before, after))
        self.assertEqual({k for k in after if not same_pattern(after[k], normalized[k])}, {"length", "chunkSize"})
        self.assertIn("application", normalized)
        with self.assertRaises(Violation):
            check(before, normalized, {})

    def test_typed_size_rejection_and_exact_control(self):
        for n in (0, 6, 7):
            plan = numbers.program(n, "long", "double")
            failure, success = calls(plan, "gridfs_bucket_open_download_stream")
            self.assertFalse(failure.expect.fields["success"])
            self.assertEqual(failure.expect.fields["error"].fields["kind"], "corrupt")
            self.assertTrue(same_pattern(failure.review.expect, success.expect))
            self.assertEqual([s.expect.fields["count"] for s in calls(plan, "stream_read")],
                             [min(n, 3), max(n - 3, 0), 0])

    def test_decimal_length_read_preserves_requested_size(self):
        for n in (6, 7):
            reads = calls(numbers.program(n, "decimal", "int"), "stream_read")
            first, restored = reads[0], reads[3]
            self.assertEqual(first.request, restored.request)
            self.assertTrue(same_pattern(first.review.expect, restored.expect))
            self.assertEqual(first.expect.fields["events"], [])
            self.assertEqual(first.expect.fields["count"], 0)
            self.assertEqual(len(first.review.expect.fields["events"]), 1)
            self.assertEqual(first.review.expect.fields["count"], 3)
        empty = calls(numbers.program(0, "decimal", "int"), "stream_read")
        self.assertTrue(all(not step.expect.fields["events"] for step in empty))
