"""Check the shared comparison runner without starting either database."""
from concurrent.futures import Future
from contextlib import redirect_stderr, redirect_stdout
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from io import StringIO
import inspect
import os
import unittest
from unittest.mock import patch

import compare
import integration
from live_comparisons import run_cases, worker_count


class RegistryTests(unittest.TestCase):
    def test_replica_group_draws_one_number_for_all_fresh_voters(self):
        from contextlib import ExitStack
        import replica_group

        with TemporaryDirectory() as temp, ExitStack() as stack, \
                patch.object(replica_group, "process") as process, \
                patch.object(replica_group.secrets, "randbelow", side_effect=[12, 98]):
            for expected in ["13", "99"]:
                cluster = replica_group.Cluster({}, "mako-mongodb", Path(temp) / expected, stack, None)
                for i in range(3):
                    cluster.start(i, fresh=True)
                    args = process.call_args.args[0]
                    self.assertEqual(args[args.index("--makoRaftBootstrap") + 1], expected)
                cluster.start(0)
                self.assertNotIn("--makoRaftBootstrap", process.call_args.args[0])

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

    def test_receipts_require_matching_inputs_and_complete_counts(self):
        from live_comparisons import completed_group
        expected = {"mako": "compiled", "mongod": "reference", "source": "snapshot",
                    "python": "python", "pymongo": "driver"}
        group = {"one": None, "two": None}
        good = {"part": 0, "identity": expected, "binary_sha256": "compiled",
                "reference_version": "8", "checks": {"one": 2, "two": 3}}
        with TemporaryDirectory() as temp:
            path = Path(temp)
            receipt = path / "checks.json"

            def saved():
                return completed_group(path, group, 0, expected)

            self.assertIsNone(saved())
            receipt.write_text("{")
            self.assertIsNone(saved())
            for bad in [{"part": 1}, {"part": False}, {"binary_sha256": "old"},
                        {"checks": {"one": 2}}, {"checks": {"two": 3, "one": 2}},
                        {"checks": {"one": True, "two": 3}}, {"reference_version": None},
                        *[{"identity": {**expected, field: "changed"}} for field in expected]]:
                receipt.write_text(json.dumps({**good, **bad}))
                self.assertIsNone(saved())
            receipt.write_text(json.dumps(good))
            self.assertEqual(saved(), ("8", "compiled", good["checks"]))
            self.assertIsNone(completed_group(path, group, 0, None))

    def test_failed_group_prevents_combined_report(self):
        from live_comparisons import compare as run_groups
        with TemporaryDirectory() as temp, patch("live_comparisons.ProcessPoolExecutor") as pool:
            first, second = Future(), Future()
            first.set_exception(AssertionError("group failed"))
            second.set_result(("8", "binary", {"suite_b": 1}))
            pool.return_value.__enter__.return_value.submit.side_effect = [first, second]
            with redirect_stderr(StringIO()) as diagnostic:
                with self.assertRaisesRegex(RuntimeError, "suite_a"):
                    run_groups({"suite_a": None, "suite_b": None}, Path(temp), 2, keep_going=True)
                self.assertIn("group failed", diagnostic.getvalue())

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
