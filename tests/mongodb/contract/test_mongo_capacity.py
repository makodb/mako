"""Use the visible test quota without changing plan identity or verdict order."""

from pathlib import Path
from threading import Barrier, current_thread
import tempfile
import unittest
from unittest.mock import patch

from mongo80 import declared_sessions, replica, routed_concerns
import run


class MongoCapacity(unittest.TestCase):
    def test_finite_invisible_and_unlimited_process_quotas(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "pids.max"
            self.assertEqual(run.mongo_workers(path), 6)
            for content, workers in (("max", 6), ("4096", 6), ("2048", 3), ("1024", 1), ("512", 0)):
                path.write_text(content + "\n")
                self.assertEqual(run.mongo_workers(path), workers)

    def test_session_kills_overlap_only_across_separate_replicas(self):
        groups = list(run.deployments(run.selected(declared_sessions.SUITE, None)))
        isolated = [g for g in groups if run.private_session_group(*g)]
        ordinary, = [g for g in groups if not run.private_session_group(*g)]
        self.assertEqual(len(isolated), 36)
        incomplete = {prefix + declared_sessions.PREFIX + declared_sessions.PATTERNS + "_lsid_" + label
                      for prefix in ("", "driver-") for label in ("empty", "owner_only")}
        self.assertTrue(incomplete <= {group[-1].name for _, group in isolated})
        for profile, group in isolated:
            self.assertEqual(profile, "replica")
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0].name, replica.BOOTSTRAP)
        self.assertFalse(run.private_session_group("standalone", isolated[0][1]))
        self.assertFalse(run.private_session_group("replica", isolated[0][1][1:]))
        selected = [isolated[0], ordinary, isolated[-1]]
        expected = [[h.name for h in group] for _, group in selected]
        caller = current_thread()
        together = Barrier(3, timeout=10)

        def record(target, binary, profile, group, report, adapter):
            self.assertEqual(target, "mongodb")
            self.assertEqual(current_thread() is caller, group is ordinary[1])
            together.wait()
            report["blocked"] = [h.name for h in group]

        with patch.object(run, "mongo_workers", return_value=2), patch.object(run, "run_group", record):
            report = run.evaluate_groups("mongodb", None, selected, None)
        self.assertEqual(report["blocked"], [name for names in expected for name in names])
        self.assertEqual([x["last"] for x in report["deploymentTimes"]], [names[-1] for names in expected])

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
