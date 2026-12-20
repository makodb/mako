import unittest

import contract
from mongo80.fields import values
from mongo80.settings import Settings
from mongo80.terms import Violation, check
import run


class SettingsTests(unittest.TestCase):
    def test_mutations_are_isolated_from_all_other_histories(self):
        plans = contract.compile_plans("all")
        groups = list(run.deployments(plans))
        self.assertEqual(set(p.name for p in plans), {p.name for _, group in groups for p in group})
        for profile, group in groups:
            if any(step.command == "setParameter" for h in group for step in h.steps):
                self.assertEqual((profile, len(group)), ("standalone", 1))
        restart = next(h for h in plans if h.name == "settings_restart")
        self.assertTrue(restart.steps[-1].reopen_before)
        self.assertIn(restart, contract.compile_plans("storage"))
        with self.assertRaises(Violation):
            check(restart.steps[-1].expect, {"ok": 1, "allowDiskUseByDefault": False}, {})

    def test_rejection_does_not_modify_the_parameter(self):
        m = Settings("invalid")
        key = "transactionLifetimeLimitSeconds"
        for value, strict, expected in ((30, True, 60), (30, False, 30), (0, False, 30)):
            m.set(key, value, strict=strict)
            m.get(key, details=True, marker=0, comment="check marker")
            step = m.m.steps[-1]
            self.assertEqual(values(step.request, "<parameter>"), [key])
            detail = {"value": expected, "settableAtRuntime": True, "settableAtStartup": True}
            check(step.expect, {"ok": 1, key: detail}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, key: {**detail, "settableAtRuntime": False}}, {})

    def test_scan_guard_is_selective(self):
        plan = run.selected("settings", "settings_scan")[0]
        queries = [s for s in plan.steps if s.command == "find"]
        self.assertEqual(["settings.no_scan" in s.rules for s in queries],
                         [True, False, False, False, True, False])
        with self.assertRaises(Violation):
            check(queries[0].expect, {"ok": 1, "cursor": {"firstBatch": []}}, {})
