from dataclasses import replace
import unittest

import contract
from mongo80 import query_telemetry as stats
from mongo80.terms import Long, Millis, Timestamp, Violation, check


class SampledQueries(unittest.TestCase):
    def test_public_transform_vectors(self):
        self.assertEqual(stats.token("v"), "lU7Z0mLRPRUL+RfAD5jhYPRRpXBsZBxS/20EzDwfOG4=")
        self.assertEqual(stats.token("testDB"), "iDlS7h5jf5HHxWPJpeHRbA+jLTNNZaqxVVkplrEkfko=")
        self.assertEqual(stats.token("test"), "w6Ax20mVkbJu4wQWAMjL8Sl+DfXAr2Zqdc3kJRB7Oo0=")
        self.assertEqual(stats.token("a"), "GDiF6ZEXkeo4kbKyKEAAViZ+2RHIVxBQV9S6b6Lu7gU=")

    def test_counts_include_a_completed_query_with_no_rows(self):
        expected = stats.distribution([3, 5, 0])
        sample = {"min": Long(0), "max": Long(5), "sum": Long(8), "sumOfSquares": stats.parse("34")}
        check(expected, sample, {})
        for change in ({"min": Long(3)}, {"sumOfSquares": stats.parse("64")}, {"sum": 8}):
            with self.assertRaises(Violation):
                check(expected, {**sample, **change}, {})

    def test_live_cursor_publishes_only_once_on_close(self):
        for kill in (False, True):
            plan = stats.partial(kill)
            before, between, after = [step.expect.fields["cursor"].fields["firstBatch"]
                                      for step in plan.steps if "statslive.results" in step.rules]
            self.assertEqual((before, between), ([], []))
            metrics = after[0].choices[0].fields["metrics"].fields
            self.assertEqual(metrics["execCount"], 1)
            self.assertEqual(metrics["docsReturned"].fields["sum"], 3 if kill else 5)
            with self.assertRaisesRegex(ValueError, "sampled statistics fixture"):
                contract.validate([replace(plan, profile="standalone")], contract.rulebook())

    def test_time_readings_preserve_the_manual_example(self):
        step = stats.stats("app", "find", [3])
        entry, = step.expect.fields["cursor"].fields["firstBatch"]
        published, = step.review.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(published, entry.choices[0])
        timestamp, date = (choice.fields["asOf"] for choice in entry.choices)
        check(timestamp, Timestamp(1), {})
        check(date, Millis(1), {})
        for pattern, wrong in ((date, 1), (date, Millis(0)), (timestamp, Millis(1)), (timestamp, Timestamp(0))):
            with self.assertRaises(Violation):
                check(pattern, wrong, {})
