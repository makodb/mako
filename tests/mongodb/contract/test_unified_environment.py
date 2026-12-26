from dataclasses import replace
import unittest

from mongo80.unified_environment import Environment, permits
import sources
import unified_environment_report as report


class UnifiedEnvironmentTests(unittest.TestCase):
    def test_serverless_is_an_explicit_input(self):
        for enabled in (False, True):
            self.assertTrue(permits("allow", enabled))
            self.assertEqual(permits("require", enabled), enabled)
            self.assertEqual(permits("forbid", enabled), not enabled)
        for flag, active in (("never", False), ("allow", 0)):
            with self.assertRaises(ValueError):
                permits(flag, active)

    def test_whole_alternatives_at_both_levels(self):
        local = Environment()
        common = [("allow", None, None)]
        alternatives = [("forbid", True, None), ("require", False, None)]
        self.assertFalse(local.accepts(common, alternatives))
        self.assertFalse(local.accepts(alternatives, common))
        self.assertTrue(local.accepts(alternatives, common, check_csfle=False))
        for other in (replace(local, serverless=True), replace(local, shared=True)):
            self.assertTrue(other.accepts(common, alternatives))
        with self.assertRaises(ValueError):
            local.accepts(common, [])

    def test_analyzer_library_server_and_minimum_are_distinct(self):
        plain = Environment()
        self.assertFalse(plain.csfle(True))
        self.assertTrue(plain.csfle(False))
        for configured in (replace(plain, shared=True), replace(plain, daemon=True)):
            self.assertFalse(configured.csfle(False))
            self.assertTrue(configured.csfle(True, (1, 21, 3)))
            self.assertFalse(configured.csfle(True, (1, 21, 4)))
            self.assertFalse(replace(configured, crypt=None).csfle(True))
            self.assertFalse(replace(configured, server=(4, 1, 99)).csfle(True))
            self.assertTrue(replace(configured, server=(4, 2, 0)).csfle(True))
        with self.assertRaises(ValueError):
            plain.csfle(False, (1, 22, 1))

    def test_model_uses_the_pinned_schema_for_thresholds(self):
        row = {"testRequirements": [{"csfle": {"minLibmongocryptVersion": "1.21"}}]}
        self.assertEqual(report.projection(row, Environment()), (True, True, False))
        self.assertEqual(report.projection(row, Environment(shared=True)), (True, True, True))
        self.assertEqual(report.projection(row, Environment(crypt=(1, 2, 0), daemon=True)), (True, True, False))
        for clause in ({}, {"minLibmongocryptVersion": "bad"}, {"version": "1.21"}):
            with self.assertRaises(ValueError):
                report.projection({"fileRequirements": [{"csfle": clause}]}, Environment())

    def test_all_sites_and_report_tables_reconcile(self):
        gates, totals, controls = report.inventory()
        self.assertEqual(totals, dict(cases=1629, linked=1058, modeled=6303, gated=2400, ignored=2,
                                      forbid=286, runnerSkip=98))
        self.assertEqual(gates["CSFLE local controls"]["modeled"], 147)
        self.assertEqual(gates["CSFLE gated"]["gated"], 1616)
        self.assertEqual(sum(counts["cases"] for counts in controls.values()), 375)
        self.assertEqual(sum(counts["gated"] for counts in controls.values()), 1616)
        self.assertIn("\n".join(report.tables()), (sources.SPEC / "environments.md").read_text())

    def test_no_unreviewed_credit_or_unsupported_serverless_branch(self):
        case = {"suite": "a", "testIndex": 0, "gate": "conditional", "fileRequirements": [{"csfle": True}]}
        sites = {"suite": "a", "testIndex": 0, "sites": [{"status": "gated"}]}
        control = {"suite": "a", "testIndex": 0, "requires": ["automaticQueryAnalysis"]}
        for rows, obligations, controls in (([case], [sites], []), ([case], [sites, sites], [control]),
                                            ([case], [], [control]), ([case], [{**sites, "sites": [
                                                {"status": "modeled"}]}], [control])):
            with self.assertRaises(ValueError):
                report.audit(rows, obligations, controls)
        hosted = {**case, "testRequirements": [{"serverless": "require"}]}
        with self.assertRaisesRegex(ValueError, "serverless-only"):
            report.audit([hosted], [sites], [control])
