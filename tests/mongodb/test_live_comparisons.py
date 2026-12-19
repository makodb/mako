"""Check the shared comparison runner without starting either database."""
from contextlib import redirect_stdout
from io import StringIO
import inspect
import os
import unittest
from unittest.mock import patch

import compare
import integration
from live_comparisons import run_cases, worker_count


class RegistryTests(unittest.TestCase):
    def test_all_independent_suites_are_selectable(self):
        suites = integration.independent_suites()
        self.assertGreater(len(suites), 0)
        for name, suite in suites.items():
            self.assertIs(compare.SUITES[name], suite)
            inspect.signature(suite).bind(None, None)
        for name, parts in compare.PARTS.items():
            self.assertGreater(parts, 1)
            inspect.signature(compare.SUITES[name]).bind(None, None, part=0)

    def test_family_counts_require_all_checks(self):
        counts = {name: 1 for name in integration.independent_suites()}
        totals = integration.family_totals(counts)
        self.assertEqual(sum(totals.values()), len(counts))
        self.assertEqual(set(totals), set(integration.INDEPENDENT))
        counts.popitem()
        with self.assertRaises(ValueError):
            integration.family_totals(counts)

    def test_part_and_order(self):
        events = []

        def check(addresses, client, *, part):
            events.append((addresses, client, part))
            return 2

        with redirect_stdout(StringIO()):
            result = run_cases({"first": check, "last": check}, [1, 2], "client", "example", 3)
            with self.assertRaises(AssertionError):
                run_cases({"empty": lambda *_: 0}, [], None, "example")
        self.assertEqual(list(result.items()), [("first", 2), ("last", 2)])
        self.assertEqual(events, [([1, 2], "client", 3)] * 2)

    def test_worker_count(self):
        key = "MAKO_MONGODB_TEST_JOBS"
        with patch.dict(os.environ):
            os.environ.pop(key, None)
            self.assertEqual(worker_count(key), 1)
            os.environ[key] = "4"
            self.assertEqual(worker_count(key), 4)
            for bad in ["", "0", "-1", "2.5", "several"]:
                os.environ[key] = bad
                with self.assertRaises(ValueError):
                    worker_count(key)


if __name__ == "__main__":
    unittest.main()
