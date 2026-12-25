"""A passed command step, a clean exit and a monitored C event are distinct."""

from copy import deepcopy
import unittest

import command_report as cr


class CommandReport(unittest.TestCase):
    def setUp(self):
        self.manifest = {"raw": 1, "client": 2}
        self.inventory = [{"command": name, "deployments": {"scope": scope}}
                          for name, scope in (("shutdown", "self-managed"), ("gone", "removed"))]
        raw = {"history": "raw", "step": 2, "suite": "all", "profile": "standalone"}
        event = {**raw, "history": "client", "step": 1, "event": 3}
        counts = {"raw": 2, "okPages": 0, "errorPages": 1, "bothPages": 0, "exitPages": 1, "requiredEvents": 1}
        kinds = {"exit": 1, "error": 1}
        self.row = {"planned": kinds, "passed": dict(kinds), "scope": "self-managed",
                    "example": {"exit": raw, "error": {**raw, "step": 1}},
                    "profiles": {"standalone": dict(kinds)}, "requiredEvents": {"passed": 1},
                    "eventExample": event}
        self.data = {"active": 1, "suites": ["all"], "eventExamples": True, "planned": counts,
                     "passed": dict(counts), "commands": {"shutdown": self.row, "gone": {"scope": "removed"}}}

    def test_exit_and_error_remain_separate_on_the_same_command(self):
        result = cr.reconcile(self.data, self.inventory, self.manifest, set())
        self.assertEqual(result["totals"]["passed"]["okPages"], 0)
        self.assertEqual(result["missingEvents"], [])
        text = cr.markdown(dict(result, revision="hash", contract="contract", auditSHA256="digest"), self.manifest)
        self.assertIn("histories.sha256#L2", text)
        self.assertIn("| `shutdown` | self-managed | — | [1/1]", text)
        self.assertIn("| `gone` | removed | — | — | — | — | — |", text)

    def test_uncredited_events_cannot_become_an_example(self):
        self.row["requiredEvents"] = {"uncredited": 1}
        self.data["passed"]["requiredEvents"] = 0
        with self.assertRaisesRegex(ValueError, "event example"):
            cr.reconcile(self.data, self.inventory, self.manifest, set())
        del self.row["eventExample"]
        result = cr.reconcile(self.data, self.inventory, self.manifest, set())
        self.assertEqual(result["missingEvents"], ["shutdown"])

    def test_legacy_audit_does_not_fabricate_event_positions(self):
        del self.data["eventExamples"]
        del self.row["eventExample"]
        result = cr.reconcile(self.data, self.inventory, self.manifest, set())
        self.assertFalse(result["eventExamples"])
        self.assertNotIn("eventExample", result["commands"]["shutdown"])

    def test_invalid_counts_scopes_and_sites(self):
        for bad in ({"planned": {"exit": True}}, {"scope": "other"}, {"passed": {"ok": 1}},
                    {"profiles": {}}, {"example": {}}, {"eventExample": {**self.row["eventExample"], "event": 0}},
                    {"eventExample": {**self.row["eventExample"], "history": "unknown"}},
                    {"requiredEvents": {"passed": 2}}, {"requiredEvents": {"optional": 1}}):
            data = deepcopy(self.data)
            data["commands"]["shutdown"].update(bad)
            with self.assertRaises(ValueError):
                cr.reconcile(data, self.inventory, self.manifest, set())
        for failed in (("raw", 2), ("client", 1)):
            with self.assertRaisesRegex(ValueError, "failed example"):
                cr.reconcile(self.data, self.inventory, self.manifest, {failed})
        self.data["commands"]["gone"]["requiredEvents"] = {"passed": 1}
        with self.assertRaisesRegex(ValueError, "removed command"):
            cr.reconcile(self.data, self.inventory, self.manifest, set())
