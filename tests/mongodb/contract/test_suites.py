"""Focused checks must use the same histories as full conformance runs."""

from collections import Counter
import unittest

import contract
from mongo80 import array_cases, bucket_cases, facet_cases, join_cases, numeric_cases, object_cases, window_cases


class SuiteTests(unittest.TestCase):
    def test_every_suite_uses_the_unique_full_run_plan(self):
        suites = contract._suites()
        full = {h.name: h for h in suites["all"]}
        self.assertEqual(len(full), len(suites["all"]))
        for name, plans in suites.items():
            with self.subTest(suite=name):
                self.assertTrue(plans)
                self.assertEqual(len({h.name for h in plans}), len(plans))
                for h in plans:
                    self.assertIn(h.name, full)
                    self.assertEqual(h, full[h.name], h.name)
        expected = Counter(h.name for label in ("wire", "client", "storage") for h in suites[label])
        self.assertEqual(expected, Counter(full.keys()))

    def test_selected_aggregation_families_have_exact_raw_and_driver_membership(self):
        families = {"facet": facet_cases, "buckets": bucket_cases, "joins": join_cases,
                    "array-expressions": array_cases, "object-expressions": object_cases,
                    "numeric": numeric_cases, "windows": window_cases}
        for name, cases in families.items():
            with self.subTest(suite=name):
                expected = [*cases.histories(), *cases.clients()]
                if name == "array-expressions":
                    expected.extend([*cases.set_histories(), *cases.set_clients()])
                self.assertCountEqual([h.name for h in contract.compile_plans(name)],
                                      [h.name for h in expected])
