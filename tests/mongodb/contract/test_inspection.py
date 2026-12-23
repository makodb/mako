import unittest

from mongo80 import inspection as checkup
from mongo80.terms import Binary, Violation, check


class ValidationTests(unittest.TestCase):
    def test_metadata_and_repair_combinations(self):
        for flag in checkup.MODES - {"metadata"}:
            self.assertEqual(checkup.rejection({"metadata": True, flag: True}), "inspect.conflict")
        self.assertEqual(checkup.rejection({"checkBSONConformance": True, "repair": True}), "inspect.conflict")
        self.assertEqual(checkup.rejection({"repair": True}, replica=True), "inspect.repair")
        self.assertIsNone(checkup.rejection({"repair": True}))
        with self.assertRaises(ValueError):
            checkup.rejection({"repair": 1})

    def test_full_inspection_counts_physical_entries_per_document(self):
        pattern = checkup.clean("db.products", True)
        identity = Binary(b"a" * 16, 4)
        env = {"collection_id": identity}
        good = {"ok": 1, "uuid": identity, "ns": "db.products", "valid": True, "errors": [], "repaired": False,
                "nrecords": 3, "nIndexes": 2, "nInvalidDocuments": 0, "nNonCompliantDocuments": 0,
                "keysPerIndex": {"_id_": 3, "by_value": 3},
                "indexDetails": {"_id_": {"valid": True}, "by_value": {"valid": True}}}
        check(pattern, good, env)
        for changed in ({"nInvalidDocuments": 1}, {"nNonCompliantDocuments": 1}, {"repaired": True},
                        {"uuid": Binary(b"b" * 16, 4)}, {"valid": False}, {"errors": ["bad"]},
                        {"keysPerIndex": {"_id_": 3, "by_value": 2}},
                        {"indexDetails": {"_id_": {"valid": True}}}):
            with self.assertRaises(Violation):
                check(pattern, {**good, **changed}, env)

    def test_schedules_read_after_rejection_and_flush_before_background(self):
        for plan in checkup.histories():
            self.assertEqual([s.command for s in plan.steps[-2:]], ["find", "listIndexes"])
            for i, step in enumerate(plan.steps):
                if step.request.get("background") and "inspect.conflict" not in step.rules:
                    key = "inspect.member_scan" if plan.profile == "replica" else "inspect.standalone"
                    self.assertIn(key, step.rules)
                    self.assertEqual(plan.steps[i - 1].command, "fsync")
                    if key == "inspect.standalone":
                        self.assertEqual(step.review.rule, "inspect.background")
                        self.assertEqual(plan.steps[i + 1].command, "listCollections")
                        denied = {"ok": 0, "code": 115, "codeName": "CommandNotSupported", "errmsg": "unsupported"}
                        check(step.expect, denied, {})
                        with self.assertRaises(Violation):
                            check(step.review.expect, denied, {})
                        for bad in ({"code": 2}, {"codeName": "BadValue"}, {"ok": 1}):
                            with self.assertRaises(Violation):
                                check(step.expect, {**denied, **bad}, {})
        calls = [s for s in checkup.client().steps if s.command == "validate"]
        self.assertEqual([list(s.request["command"])[1] for s in calls], ["metadata", "full"])
