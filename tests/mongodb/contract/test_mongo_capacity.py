"""Use the visible test quota without changing plan identity or verdict order."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from mongo80 import replica, routed_concerns
import run


class MongoCapacity(unittest.TestCase):
    def test_finite_invisible_and_unlimited_process_quotas(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "pids.max"
            self.assertEqual(run.mongo_workers(path), 6)
            for content, workers in (("max", 6), ("4096", 6), ("2048", 3), ("1024", 1), ("512", 0)):
                path.write_text(content + "\n")
                self.assertEqual(run.mongo_workers(path), workers)

    def test_low_limit_preserves_bootstraps_and_each_verdict(self):
        groups = list(run.deployments(run.selected(routed_concerns.SUITE, None)))
        self.assertGreater(len(groups), 2)
        def record(target, binary, profile, group, report, adapter):
            self.assertEqual((target, profile), ("mongodb", replica.SHARDS))
            self.assertEqual(group[0].name, replica.SHARDS_INIT)
            report["passedHistories"] = len(group)
            report["passingWitnesses"] = {"case": 1}
            report["blocked"] = [group[-1].name]

        def evaluate(workers):
            with patch.object(run, "mongo_workers", return_value=workers), patch.object(run, "run_group", record):
                report = run.evaluate_groups("mongodb", None, groups, None)
                for item in report["deploymentTimes"]:
                    del item["seconds"]
                return report

        with patch.object(run, "ThreadPoolExecutor", side_effect=AssertionError("unexpected concurrency")):
            serial = evaluate(0)
        self.assertEqual(serial["blocked"], [group[-1].name for _, group in groups])
        self.assertEqual(serial["passingWitnesses"], {"case": len(groups)})
        self.assertEqual(evaluate(3), serial)
