"""Keep tolerance local to the published double comparisons and preserve all other observables."""

from copy import deepcopy
from dataclasses import replace
from math import inf, nan, nextafter
import unittest

import contract_export
import run
from mongo80 import bucket_cases as cases, stable_client
from mongo80.terms import Bag, Long, Number, PreferredPartition, Unsupported, Violation, check


def values(rule):
    return [{"_id": {"min": rule.cuts[i] / 1000, "max": rule.cuts[i + 1] / 1000},
             "count": len(group), "members": list(group)} for i, group in enumerate(rule.groups)]


class PrecisionTests(unittest.TestCase):
    def test_integral_normalization_uses_one_scale_for_the_whole_series(self):
        from mongo80 import granularity as g
        for name, table in g.SERIES.items():
            places = 0 if name == "1-2-5" else 1 if name in ("R5", "E6", "E12", "E24") else 2
            self.assertEqual(g.integral_scale(table), places)
        for name, member, degree, expected in (("1-2-5", 200, -1, 2 * 0.1), ("E6", 330, 0, 33 * 0.1),
                                                ("E24", 820, 0, 82 * 0.1), ("R40", 236, -1, 236 * 0.001),
                                                ("E192", 920, 0, 920 * 0.01)):
            self.assertEqual(g.integral_edge(g.SERIES[name], member, degree), expected)
        with self.assertRaises(Unsupported):
            g.integral_edge(g.SERIES["E6"], 820, 0)

    def test_secondary_multiplier_is_exact_on_both_paths(self):
        checked = 0
        for wire, client in zip(self.raw, self.client, strict=True):
            if wire.name.endswith("_R80"):
                continue
            for step, call in zip(wire.steps[1:-1], client.steps[1:-1], strict=True):
                reviewed = step.review.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(reviewed, call.review.expect.fields["rows"])
                predictions = [{"_id": {key: member.value for key, member in part["_id"].items()},
                                "members": list(part["members"]), "count": part["count"]}
                               for part in reviewed.members]
                primary = step.expect.fields["cursor"].fields["firstBatch"]
                check(primary, predictions, {})
                check(reviewed, predictions, {})
                low = predictions[0]["_id"]["min"]
                predictions[0]["_id"]["min"] = nextafter(low, inf)
                check(primary, predictions, {})
                with self.assertRaises(Violation):
                    check(reviewed, predictions, {})
                checked += 1
        self.assertEqual(checked, 22)

    @classmethod
    def setUpClass(cls):
        cls.raw = list(cases.precision_histories(driver=False))
        cls.client = list(stable_client.ordinary(cases.precision_histories(driver=True)))

    def test_twenty_four_partitions_per_path_leave_exact_cases_alone(self):
        self.assertEqual(len(self.raw), 12)
        tested = set()
        for plan, driver in zip(self.raw, self.client, strict=True):
            self.assertEqual((len(plan.steps), len(driver.steps)), (4, 4))
            for a, b in zip(plan.steps[1:3], driver.steps[1:3], strict=True):
                pipeline = a.request["pipeline"]
                self.assertEqual(pipeline[0], {"$sort": {"_id": -1}})
                self.assertEqual(pipeline, b.request["pipeline"])
                spec = pipeline[1]["$bucketAuto"]
                tested.add((spec["granularity"], spec["buckets"]))
                self.assertIn("bucket.precision", a.rules)
                self.assertNotIn("bucket.series", a.rules)
                self.assertIn("client.bucket_precision", b.rules)
                partition = a.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(partition, b.expect.fields["rows"])
                self.assertEqual(contract_export.term(partition)["$type"], "terms.PreferredPartition")
                actual = values(partition)
                check(partition, actual[::-1], {})
                for row in actual:
                    low, high = row["_id"]["min"], row["_id"]["max"]
                    self.assertGreaterEqual(min(abs(k - edge) for k in cases.INTERIOR for edge in (low, high)), 0.0009)
                    matches = [n for n, k in enumerate(cases.INTERIOR) if low <= k < high]
                    self.assertEqual(row["members"], matches[::-1])
        self.assertEqual(tested, {(s, n) for s in cases.SERIES for n in (4, 7)})
        for plan in cases.histories():
            if plan.name.startswith("aggregate-preferred_"):
                self.assertNotIn("bucket.precision", plan.steps[1].rules)
                self.assertNotIsInstance(plan.steps[1].expect.fields["cursor"].fields["firstBatch"], PreferredPartition)

    def test_only_finite_nearby_doubles_or_exact_integers(self):
        for value in (1, Long(1), 1.0, 1.00009, 0.99991, nextafter(1.0, 0)):
            self.assertTrue(PreferredPartition.close(value, 1000))
        for value in (False, True, 0.9998, 1.0002, nan, inf, -inf, "1", None, {}, [1]):
            self.assertFalse(PreferredPartition.close(value, 1000))

    def test_adjoining_bounds_must_still_be_the_same_bson_value(self):
        rule = PreferredPartition((250, 1000, 2000), ((1,), (2, 0)))
        actual = values(rule)
        for changed in (1, Long(1), nextafter(1.0, 0), 1.00009):
            right = deepcopy(actual[1])
            right["_id"]["min"] = changed
            with self.assertRaisesRegex(Violation, "shared boundary"):
                check(rule, [actual[0], right], {})
            left = deepcopy(actual[0])
            left["_id"]["max"] = changed
            check(rule, [right, left], {})

    def test_reject_duplicates_counts_order_fields_and_numeric_aliases(self):
        rule = PreferredPartition((250, 1000, 2000), ((1,), (2, 0)))
        a, b = values(rule)
        for change in ({"count": 2.0}, {"count": Long(2)}, {"count": 3}, {"members": [0, 2]},
                       {"members": [2, False]}, {"members": [2, Long(0)]}, {"extra": {}},
                       {"_id": {"min": 1, "max": 2, "extra": 0}}, {"_id": {"min": 1.0, "max": 2.001}}):
            with self.assertRaises(Violation):
                check(rule, [a, {**b, **change}], {})
        for actual in ([a], [a, a], [a, b, b], [None, b], None, 2):
            with self.assertRaises(Violation):
                check(rule, actual, {})

    def test_reject_invalid_partitions_and_ties(self):
        for cuts in ((1, 2), (1, 1, 2), (0, 1, 2), (10, 9, 11), (True, 5, 10), (1, 2, 10001)):
            with self.assertRaises(Unsupported):
                PreferredPartition(cuts, ((1,), (0,)))
        for groups in (((1,), (1,)), ((0,), (2,)), ((), (0,)), ((0,), (True,))):
            with self.assertRaises(Unsupported):
                PreferredPartition((1, 2, 3), groups)
        result = Bag([{"_id": {"min": Number(n), "max": Number(n + 1)}, "members": [n - 1], "count": 1}
                      for n in (1, 2)])
        with self.assertRaisesRegex(Unsupported, "near a boundary"):
            cases.precision(cases.records(1.00001, 2.5), result)

    def test_frozen_suffix_only(self):
        for plan in (self.raw[0], self.client[0]):
            self.assertFalse(run.independent_tail(plan, 1))
            for index in (2, 3):
                self.assertTrue(run.independent_tail(plan, index))
                self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[::-1]), index))
