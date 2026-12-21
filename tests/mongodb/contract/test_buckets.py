import unittest

from mongo80 import bucket_cases as cases
from mongo80.aggregation import pipeline
from mongo80.buckets import InvalidBucket, PREFERRED
from mongo80.terms import Bag, Long, Unsupported, Violation, check


class BucketTests(unittest.TestCase):
    def test_half_open_edges_and_no_empty_buckets(self):
        rows = [{"v": key} for key in (-1, 0, 5, 6, 15)]
        result = pipeline(rows, [cases.fixed([0, 5, 10, 15], default=15)], set())
        expected = [{"_id": 0, "count": 1}, {"_id": 5, "count": 2}, {"_id": 15, "count": 2}]
        check(result, expected, {})
        for wrong in (expected[:-1], expected + [{"_id": 10, "count": 0}],
                      [*expected[:2], {"_id": 15, "count": 1}]):
            with self.assertRaises(Violation):
                check(result, wrong, {})

    def test_input_order_and_explicit_outputs(self):
        result = pipeline(cases.samples(), cases.folded(), set())
        self.assertIsInstance(result, Bag)
        entries = {row["_id"]: row for row in result.members}
        self.assertEqual(entries[20], {"_id": 20, "members": [4, 7], "total": 19})
        self.assertNotIn("count", entries[10])
        with self.assertRaises(Unsupported):
            pipeline(cases.samples(), cases.folded()[1:], set())

    def test_invalid_configuration_is_distinct_from_an_unsupported_model_choice(self):
        for spec, reason in ((cases.fixed([1]), "boundaries"), (cases.fixed([1, 1]), "boundaries"),
                             (cases.fixed([0, 2], default=0), "default_range"),
                             (cases.fixed([0, 20]), "unmatched"), (cases.auto(0), "positive")):
            with self.assertRaisesRegex(InvalidBucket, reason):
                pipeline(cases.samples(), [spec], set())
        for spec in (cases.auto(3), cases.auto(2, granularity="R20"), cases.auto(Long(1))):
            with self.assertRaises(Unsupported):
                pipeline(cases.samples(), [spec], set())

    def test_automatic_maximum_is_inclusive_only_at_the_end(self):
        rows = [{"v": k} for k in (2, 5, 10, 0)]
        result = pipeline(rows, [cases.auto(2)], set())
        a = {"_id": {"min": 0, "max": 5}, "count": 2}
        b = {"_id": {"min": 5, "max": 10}, "count": 2}
        check(result, [b, a], {})
        for wrong in ([a, a], [a, {**b, "count": 1}], [a, {**b, "_id": {"min": 5, "max": 11}}]):
            with self.assertRaises(Violation):
                check(result, wrong, {})
        with self.assertRaises(Unsupported):
            pipeline([{"v": k} for k in (1, 2, 2, 3)], [cases.auto(2)], set())

    def test_preferred_edges_cover_every_row_once(self):
        rows = [{"_id": k} for k in reversed(range(100))]
        counts = {"R20": [20, 20, 23, 27, 10], "E24": [20, 23, 25, 23, 9],
                  "POWERSOF2": [32, 32, 36], "1-2-5": [20, 30, 50]}
        self.assertEqual(set(PREFERRED), set(counts))
        for name, expected in counts.items():
            rules = set()
            result = pipeline(rows, [cases.auto(5, "$_id", granularity=name)], rules)
            self.assertIn("bucket.preferred", rules)
            self.assertEqual([bucket["count"] for bucket in result.members], expected)
            self.assertEqual(sum(expected), len(rows))

    def test_bad_requests_have_an_error_step_and_a_final_data_check(self):
        plan = next(h for h in cases.histories() if h.name == "aggregate-bad_buckets")
        self.assertEqual(plan.steps[-1].command, "find")
        for step in plan.steps[1:-1]:
            check(step.expect, {"ok": 0, "code": 2, "errmsg": "invalid"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "cursor": {"firstBatch": []}}, {})
